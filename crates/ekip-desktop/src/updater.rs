use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc as std_mpsc, Arc};
use std::time::{Duration, Instant};

use reqwest::header::{HeaderMap, HeaderValue, ACCEPT, USER_AGENT};
use reqwest::{redirect, Client, StatusCode, Url};
use ring::digest::{Context, SHA256};
use ring::rand::{SecureRandom, SystemRandom};
use semver::Version;
use serde::Deserialize;
use tokio::runtime::Handle;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

fn hex_encode_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

pub const GITHUB_OWNER: &str = "Yasin-Az";
pub const GITHUB_REPO: &str = "Ekip";
pub const USER_AGENT_VALUE: &str = "Ekip-Updater";
pub const ACCEPT_HEADER_VALUE: &str = "application/vnd.github+json";

const CHECK_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const CHECK_REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const DOWNLOAD_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const DOWNLOAD_REQUEST_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_API_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const MAX_CHECKSUM_BYTES: usize = 256 * 1024;

const ALLOWED_ASSET_CDN_HOSTS: &[&str] = &[
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "github-releases.githubusercontent.com",
];

pub fn releases_page_url() -> String {
    format!("https://github.com/{GITHUB_OWNER}/{GITHUB_REPO}/releases")
}

pub fn releases_api_url() -> String {
    format!("https://api.github.com/repos/{GITHUB_OWNER}/{GITHUB_REPO}/releases?per_page=10")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseAssetInfo {
    pub name: String,
    pub download_url: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag_name: String,
    pub version: Version,
    pub name: String,
    pub body: String,
    pub html_url: String,
    pub prerelease: bool,
    pub exe_asset: Option<ReleaseAssetInfo>,
    pub checksum_asset: Option<ReleaseAssetInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheckOutcome {
    UpToDate {
        current_version: String,
        latest_tag: Option<String>,
        releases_url: String,
    },
    UpdateAvailable(ReleaseInfo),
}

#[derive(Debug, Clone)]
pub enum UpdaterEvent {
    CheckSucceeded(UpdateCheckOutcome),
    CheckFailed {
        message: String,
        releases_url: String,
    },
    DownloadProgress {
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
    },
    Verifying,
    ApplyingUpdate,
    DownloadCancelled,
    DownloadFailed {
        message: String,
        release_url: String,
    },
    RestartRequired,
}

#[derive(Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    html_url: String,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

#[derive(Debug, Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

#[derive(Clone)]
pub struct UpdaterController {
    runtime: Handle,
    tx: std_mpsc::Sender<UpdaterEvent>,
    ctx: egui::Context,
    next_download_id: Arc<AtomicU64>,
    active_download_cancel: Arc<std::sync::Mutex<Option<(u64, CancellationToken)>>>,
}

impl UpdaterController {
    pub fn new(runtime: Handle, ctx: egui::Context) -> (Self, std_mpsc::Receiver<UpdaterEvent>) {
        let (tx, rx) = std_mpsc::channel();
        let ctrl = Self {
            runtime,
            tx,
            ctx,
            next_download_id: Arc::new(AtomicU64::new(1)),
            active_download_cancel: Arc::new(std::sync::Mutex::new(None)),
        };
        (ctrl, rx)
    }

    pub fn check_for_updates(&self) {
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        self.runtime.spawn(async move {
            let outcome = check_github_releases().await;
            let ev = match outcome {
                Ok(res) => UpdaterEvent::CheckSucceeded(res),
                Err(msg) => UpdaterEvent::CheckFailed {
                    message: msg,
                    releases_url: releases_page_url(),
                },
            };
            let _ = tx.send(ev);
            ctx.request_repaint();
        });
    }

    pub fn start_download_and_apply(&self, release: ReleaseInfo) {
        let download_id = self.next_download_id.fetch_add(1, Ordering::Relaxed);
        let cancel = CancellationToken::new();
        {
            let mut guard = self.active_download_cancel.lock().unwrap();
            if let Some((_, prev)) = guard.replace((download_id, cancel.clone())) {
                prev.cancel();
            }
        }

        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        let release_url = release.html_url.clone();
        let cancel_slot = self.active_download_cancel.clone();

        self.runtime.spawn(async move {
            let res = download_verify_and_apply(&release, &cancel, &tx, &ctx).await;
            {
                let mut guard = cancel_slot.lock().unwrap();
                if guard.as_ref().is_some_and(|(id, _)| *id == download_id) {
                    *guard = None;
                }
            }
            match res {
                Ok(()) => {
                    let _ = tx.send(UpdaterEvent::RestartRequired);
                }
                Err(DownloadApplyOutcome::Cancelled) => {
                    let _ = tx.send(UpdaterEvent::DownloadCancelled);
                }
                Err(DownloadApplyOutcome::Error(msg)) => {
                    let _ = tx.send(UpdaterEvent::DownloadFailed {
                        message: msg,
                        release_url,
                    });
                }
            }
            ctx.request_repaint();
        });
    }

    pub fn cancel_download(&self) {
        if let Ok(guard) = self.active_download_cancel.lock() {
            if let Some((_, tok)) = guard.as_ref() {
                tok.cancel();
            }
        }
    }
}

enum DownloadApplyOutcome {
    Cancelled,
    Error(String),
}

pub fn current_app_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).unwrap_or_else(|_| Version::new(0, 0, 0))
}

pub fn parse_semver_tag(tag: &str) -> Option<Version> {
    let trimmed = tag.trim();
    let stripped = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    Version::parse(stripped).ok()
}

fn raw_path_has_encoded_dot(raw: &str) -> bool {
    let after_scheme = raw.split_once("://").map_or(raw, |(_, rest)| rest);
    let path_and_more = after_scheme.find('/').map_or("", |i| &after_scheme[i..]);
    let path_only = path_and_more.split(['?', '#']).next().unwrap_or("");
    path_only.to_ascii_lowercase().contains("%2e")
}

pub fn is_allowed_update_url_str(raw: &str) -> bool {
    if raw_path_has_encoded_dot(raw) {
        return false;
    }
    Url::parse(raw).is_ok_and(|u| is_allowed_update_url(&u))
}

pub fn is_allowed_update_url(url: &Url) -> bool {
    if url.scheme() != "https" {
        return false;
    }
    if url.port().is_some_and(|p| p != 443) {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let lower_host = host.to_ascii_lowercase();
    let lower_path = url.path().to_ascii_lowercase();
    if lower_path.contains("%2e") {
        return false;
    }
    if lower_host == "github.com" {
        let repo_prefix = format!("/{GITHUB_OWNER}/{GITHUB_REPO}").to_ascii_lowercase();
        return lower_path == repo_prefix || lower_path.starts_with(&format!("{repo_prefix}/"));
    }
    if lower_host == "api.github.com" {
        let api_prefix = format!("/repos/{GITHUB_OWNER}/{GITHUB_REPO}").to_ascii_lowercase();
        return lower_path == api_prefix || lower_path.starts_with(&format!("{api_prefix}/"));
    }
    ALLOWED_ASSET_CDN_HOSTS.iter().any(|allowed| *allowed == lower_host)
}

pub fn old_exe_path(current_exe: &Path) -> PathBuf {
    let mut os = current_exe.as_os_str().to_os_string();
    os.push(".old");
    PathBuf::from(os)
}

pub fn temp_update_path_for(current_exe: &Path) -> Result<PathBuf, String> {
    let dir = current_exe
        .parent()
        .ok_or_else(|| "Unable to determine application directory for update.".to_string())?;
    let mut rnd = [0u8; 16];
    SystemRandom::new()
        .fill(&mut rnd)
        .map_err(|_| "OS CSPRNG failed generating temporary update filename.".to_string())?;
    let name = format!("ekip_update_{}.tmp", hex_encode_lower(&rnd));
    Ok(dir.join(name))
}

async fn read_response_capped(
    mut resp: reqwest::Response,
    max_bytes: usize,
    cancel: Option<&CancellationToken>,
) -> Result<Vec<u8>, String> {
    if let Some(len) = resp.content_length() {
        if len as usize > max_bytes || len > max_bytes as u64 {
            return Err(format!("Response exceeds maximum allowed size ({max_bytes} bytes)."));
        }
    }
    let mut out = Vec::new();
    loop {
        let chunk_res = if let Some(tok) = cancel {
            tokio::select! {
                _ = tok.cancelled() => return Err("__CANCELLED__".to_string()),
                r = resp.chunk() => r,
            }
        } else {
            resp.chunk().await
        };
        let chunk = chunk_res.map_err(|e| format!("Failed reading HTTP response: {e}"))?;
        let Some(chunk) = chunk else {
            break;
        };
        if out.len().saturating_add(chunk.len()) > max_bytes {
            return Err(format!("Response exceeds maximum allowed size ({max_bytes} bytes)."));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// Remove any leftover `<current_exe>.old` left behind by a prior self-update.
pub fn cleanup_stale_old_executable() {
    if let Ok(exe) = std::env::current_exe() {
        let old = old_exe_path(&exe);
        if old.exists() {
            match fs::remove_file(&old) {
                Ok(()) => info!("Cleaned up previous update backup: {}", old.display()),
                Err(err) => warn!(
                    "Could not remove previous update backup {}: {}",
                    old.display(),
                    err
                ),
            }
        }
    }
}

#[allow(deprecated)]
fn ensure_crypto_provider_installed() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

fn build_github_client(connect_timeout: Duration, request_timeout: Duration) -> Result<Client, String> {
    ensure_crypto_provider_installed();

    let mut headers = HeaderMap::new();
    headers.insert(USER_AGENT, HeaderValue::from_static(USER_AGENT_VALUE));
    headers.insert(ACCEPT, HeaderValue::from_static(ACCEPT_HEADER_VALUE));

    let redirect_policy = redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 8 {
            return attempt.error("Too many HTTP redirects while contacting GitHub.");
        }
        if !is_allowed_update_url(attempt.url()) {
            let blocked_host = attempt
                .url()
                .host_str()
                .unwrap_or("<unknown>")
                .to_string();
            return attempt.error(format!(
                "Blocked redirect to untrusted or non-HTTPS URL: {blocked_host}"
            ));
        }
        attempt.follow()
    });

    Client::builder()
        .https_only(true)
        .default_headers(headers)
        .connect_timeout(connect_timeout)
        .timeout(request_timeout)
        .redirect(redirect_policy)
        .build()
        .map_err(|e| format!("Failed initializing HTTPS updater client: {e}"))
}

fn format_reqwest_error(err: &reqwest::Error) -> String {
    if err.is_timeout() {
        "Connection to GitHub timed out. Please try again.".to_string()
    } else if err.is_connect() {
        "Unable to connect to GitHub. Check your internet connection.".to_string()
    } else if err.is_redirect() {
        format!("Blocked unsafe redirect during update: {err}")
    } else {
        format!("Network error while contacting GitHub: {err}")
    }
}

fn format_http_error(status: StatusCode, headers: &HeaderMap, body_text: &str) -> String {
    if status == StatusCode::NOT_FOUND {
        return format!(
            "GitHub repository releases were not found (HTTP 404) for {GITHUB_OWNER}/{GITHUB_REPO}."
        );
    }
    let rate_remaining_zero = headers
        .get("x-ratelimit-remaining")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim() == "0");
    if status == StatusCode::TOO_MANY_REQUESTS
        || (status == StatusCode::FORBIDDEN
            && (rate_remaining_zero || body_text.to_ascii_lowercase().contains("rate limit")))
    {
        return "GitHub API rate limit reached. Please wait a bit before checking again."
            .to_string();
    }
    if status == StatusCode::FORBIDDEN {
        return "GitHub API access denied (HTTP 403).".to_string();
    }
    format!("GitHub returned HTTP {} while checking for updates.", status.as_u16())
}

pub async fn check_github_releases() -> Result<UpdateCheckOutcome, String> {
    let url = releases_api_url();
    check_github_releases_at(&url, &current_app_version()).await
}

pub async fn check_github_releases_at(
    api_url: &str,
    current_ver: &Version,
) -> Result<UpdateCheckOutcome, String> {
    if raw_path_has_encoded_dot(api_url) {
        return Err("Refusing non-HTTPS or untrusted update check URL.".to_string());
    }
    let parsed_url =
        Url::parse(api_url).map_err(|e| format!("Invalid GitHub API URL: {e}"))?;
    if !is_allowed_update_url(&parsed_url) {
        return Err("Refusing non-HTTPS or untrusted update check URL.".to_string());
    }

    let client = build_github_client(CHECK_CONNECT_TIMEOUT, CHECK_REQUEST_TIMEOUT)?;
    let resp = client
        .get(parsed_url)
        .send()
        .await
        .map_err(|e| format_reqwest_error(&e))?;

    let status = resp.status();
    let headers = resp.headers().clone();
    let body_bytes = read_response_capped(resp, MAX_API_RESPONSE_BYTES, None).await?;

    if !status.is_success() {
        let snippet = String::from_utf8_lossy(&body_bytes);
        return Err(format_http_error(status, &headers, &snippet));
    }

    select_update_from_releases_json(&body_bytes, current_ver)
}

pub fn select_update_from_releases_json(
    json_bytes: &[u8],
    current_ver: &Version,
) -> Result<UpdateCheckOutcome, String> {
    let releases: Vec<GitHubRelease> = serde_json::from_slice(json_bytes)
        .map_err(|e| format!("Failed parsing GitHub releases metadata: {e}"))?;

    let highest = releases
        .into_iter()
        .filter(|r| !r.draft && !r.prerelease)
        .filter_map(|r| {
            let parsed = parse_semver_tag(&r.tag_name)?;
            let info = build_release_info(r, parsed);
            // Skip Android-only or non-Windows releases that do not ship `Ekip.exe`
            info.exe_asset.as_ref()?;
            Some(info)
        })
        .max_by(|a, b| a.version.cmp(&b.version));

    match highest {
        None => Ok(UpdateCheckOutcome::UpToDate {
            current_version: format!("v{current_ver}"),
            latest_tag: None,
            releases_url: releases_page_url(),
        }),
        Some(best) => {
            if best.version > *current_ver {
                Ok(UpdateCheckOutcome::UpdateAvailable(best))
            } else {
                Ok(UpdateCheckOutcome::UpToDate {
                    current_version: format!("v{current_ver}"),
                    latest_tag: Some(best.tag_name),
                    releases_url: best.html_url,
                })
            }
        }
    }
}

fn build_release_info(rel: GitHubRelease, version: Version) -> ReleaseInfo {
    let valid_assets: Vec<ReleaseAssetInfo> = rel
        .assets
        .into_iter()
        .filter_map(|a| {
            if !is_allowed_update_url_str(&a.browser_download_url) {
                return None;
            }
            Some(ReleaseAssetInfo {
                name: a.name,
                download_url: a.browser_download_url,
                size: a.size,
            })
        })
        .collect();

    // Locate exact Windows `Ekip.exe` asset (case-insensitive) so Android-only releases are skipped.
    let exe_asset = valid_assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("Ekip.exe"))
        .cloned();

    // Locate optional checksum file (SHA256SUMS.txt or *.sha256), preferring exact match if present
    let checksum_asset = valid_assets
        .iter()
        .filter(|a| {
            let lower = a.name.to_ascii_lowercase();
            lower == "sha256sums.txt" || lower.ends_with(".sha256")
        })
        .max_by_key(|a| {
            let lower = a.name.to_ascii_lowercase();
            if lower == "sha256sums.txt" {
                2u8
            } else if exe_asset
                .as_ref()
                .is_some_and(|exe| lower == format!("{}.sha256", exe.name.to_ascii_lowercase()))
            {
                3u8
            } else {
                1u8
            }
        })
        .cloned();

    let display_name = rel
        .name
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| rel.tag_name.clone());

    let safe_html_url = if is_allowed_update_url_str(&rel.html_url) {
        Url::parse(&rel.html_url)
            .ok()
            .map(|u| u.to_string())
            .unwrap_or_else(releases_page_url)
    } else {
        releases_page_url()
    };

    ReleaseInfo {
        tag_name: rel.tag_name,
        version,
        name: display_name,
        body: rel.body.unwrap_or_default().trim().to_string(),
        html_url: safe_html_url,
        prerelease: rel.prerelease,
        exe_asset,
        checksum_asset,
    }
}

pub fn parse_sha256_for_asset(checksum_text: &str, asset_name: &str) -> Option<String> {
    let target = asset_name.trim().to_ascii_lowercase();
    let mut single_line_candidate: Option<String> = None;
    let mut line_count = 0usize;

    for raw_line in checksum_text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        line_count += 1;
        let mut parts = line.split_whitespace();
        let Some(hash_token) = parts.next() else {
            continue;
        };
        if !is_valid_sha256_hex(hash_token) {
            continue;
        }
        let lower_hash = hash_token.to_ascii_lowercase();
        if let Some(file_token) = parts.next() {
            let cleaned = file_token
                .trim_start_matches('*')
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(file_token)
                .to_ascii_lowercase();
            if cleaned == target {
                return Some(lower_hash);
            }
        } else {
            single_line_candidate = Some(lower_hash);
        }
    }

    if line_count == 1 {
        single_line_candidate
    } else {
        None
    }
}

fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

struct TempUpdateGuard {
    path: PathBuf,
    disarmed: bool,
}

impl TempUpdateGuard {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            disarmed: false,
        }
    }

    fn disarm(&mut self) {
        self.disarmed = true;
    }
}

impl Drop for TempUpdateGuard {
    fn drop(&mut self) {
        if !self.disarmed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

async fn stream_release_binary(
    client: &Client,
    asset_url: Url,
    asset_size: u64,
    tmp_path: &Path,
    cancel: &CancellationToken,
    tx: &std_mpsc::Sender<UpdaterEvent>,
    ctx: &egui::Context,
) -> Result<(u64, String), DownloadApplyOutcome> {
    // Create temp file atomically with create_new(true) to eliminate symlink/TOCTOU races.
    let tmp_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(tmp_path)
        .map_err(|err| {
            DownloadApplyOutcome::Error(format_fs_permission_error("write temporary update file", err))
        })?;
    let mut writer = BufWriter::new(tmp_file);

    let mut resp = tokio::select! {
        _ = cancel.cancelled() => {
            return Err(DownloadApplyOutcome::Cancelled);
        }
        res = client.get(asset_url).send() => {
            res.map_err(|e| DownloadApplyOutcome::Error(format_reqwest_error(&e)))?
        }
    };

    if !resp.status().is_success() {
        return Err(DownloadApplyOutcome::Error(format!(
            "Failed downloading update asset (HTTP {}).",
            resp.status().as_u16()
        )));
    }

    if !is_allowed_update_url(resp.url()) {
        return Err(DownloadApplyOutcome::Error(
            "Download final URL is not on an allowed HTTPS host.".to_string(),
        ));
    }

    let total_bytes = resp
        .content_length()
        .filter(|&len| len > 0)
        .or_else(|| (asset_size > 0).then_some(asset_size));

    let _ = tx.send(UpdaterEvent::DownloadProgress {
        downloaded_bytes: 0,
        total_bytes,
    });
    ctx.request_repaint();

    let mut hasher = Context::new(&SHA256);
    let mut downloaded_bytes: u64 = 0;
    let mut last_emit = Instant::now();
    let mut last_emit_bytes: u64 = 0;

    loop {
        let next_chunk = tokio::select! {
            _ = cancel.cancelled() => {
                return Err(DownloadApplyOutcome::Cancelled);
            }
            chunk_res = resp.chunk() => {
                chunk_res.map_err(|e| {
                    DownloadApplyOutcome::Error(format!("Update download interrupted: {e}"))
                })?
            }
        };

        let Some(chunk) = next_chunk else {
            break;
        };

        writer.write_all(&chunk).map_err(|err| {
            DownloadApplyOutcome::Error(format_fs_permission_error("save downloaded update", err))
        })?;
        hasher.update(&chunk);
        downloaded_bytes += chunk.len() as u64;

        if downloaded_bytes.saturating_sub(last_emit_bytes) >= 65_536
            || last_emit.elapsed() >= Duration::from_millis(60)
        {
            let _ = tx.send(UpdaterEvent::DownloadProgress {
                downloaded_bytes,
                total_bytes,
            });
            ctx.request_repaint();
            last_emit = Instant::now();
            last_emit_bytes = downloaded_bytes;
        }
    }

    writer.flush().map_err(|err| {
        DownloadApplyOutcome::Error(format_fs_permission_error("flush update file to disk", err))
    })?;

    let _ = tx.send(UpdaterEvent::DownloadProgress {
        downloaded_bytes,
        total_bytes,
    });
    Ok((downloaded_bytes, hex_encode_lower(hasher.finish().as_ref())))
}

async fn download_verify_and_apply(
    release: &ReleaseInfo,
    cancel: &CancellationToken,
    tx: &std_mpsc::Sender<UpdaterEvent>,
    ctx: &egui::Context,
) -> Result<(), DownloadApplyOutcome> {
    let exe_asset = release.exe_asset.as_ref().ok_or_else(|| {
        DownloadApplyOutcome::Error(
            "This release does not contain a Windows .exe asset yet.".to_string(),
        )
    })?;

    let asset_url = Url::parse(&exe_asset.download_url)
        .map_err(|e| DownloadApplyOutcome::Error(format!("Invalid asset URL: {e}")))?;
    if !is_allowed_update_url(&asset_url) {
        return Err(DownloadApplyOutcome::Error(
            "Refusing download from non-HTTPS or untrusted host.".to_string(),
        ));
    }

    let current_exe = std::env::current_exe().map_err(|e| {
        DownloadApplyOutcome::Error(format!("Unable to locate current executable: {e}"))
    })?;
    let tmp_path = temp_update_path_for(&current_exe).map_err(DownloadApplyOutcome::Error)?;
    let mut guard = TempUpdateGuard::new(tmp_path.clone());

    let client = build_github_client(DOWNLOAD_CONNECT_TIMEOUT, DOWNLOAD_REQUEST_TIMEOUT)
        .map_err(DownloadApplyOutcome::Error)?;

    let (_downloaded, actual_sha256) = stream_release_binary(
        &client,
        asset_url,
        exe_asset.size,
        &tmp_path,
        cancel,
        tx,
        ctx,
    )
    .await?;

    let _ = tx.send(UpdaterEvent::Verifying);
    ctx.request_repaint();

    // Fail closed: require a verified SHA-256 checksum before applying any self-update.
    let cs_asset = release.checksum_asset.as_ref().ok_or_else(|| {
        DownloadApplyOutcome::Error(
            "This release does not include a SHA-256 checksum file (SHA256SUMS.txt). Refusing unverified self-update."
                .to_string(),
        )
    })?;
    let cs_url = Url::parse(&cs_asset.download_url)
        .map_err(|e| DownloadApplyOutcome::Error(format!("Invalid checksum asset URL: {e}")))?;
    if !is_allowed_update_url(&cs_url) {
        return Err(DownloadApplyOutcome::Error(
            "Checksum URL is not on an allowed HTTPS host.".to_string(),
        ));
    }

    let cs_resp = tokio::select! {
        _ = cancel.cancelled() => {
            return Err(DownloadApplyOutcome::Cancelled);
        }
        res = client.get(cs_url).send() => {
            res.map_err(|e| {
                DownloadApplyOutcome::Error(format!("Failed downloading checksum file: {e}"))
            })?
        }
    };
    if !cs_resp.status().is_success() {
        return Err(DownloadApplyOutcome::Error(format!(
            "Failed fetching checksum file (HTTP {}).",
            cs_resp.status().as_u16()
        )));
    }
    if !is_allowed_update_url(cs_resp.url()) {
        return Err(DownloadApplyOutcome::Error(
            "Checksum final URL is not on an allowed HTTPS host.".to_string(),
        ));
    }
    let cs_bytes = read_response_capped(cs_resp, MAX_CHECKSUM_BYTES, Some(cancel))
        .await
        .map_err(|e| {
            if e == "__CANCELLED__" {
                DownloadApplyOutcome::Cancelled
            } else {
                DownloadApplyOutcome::Error(e)
            }
        })?;
    let cs_text = String::from_utf8_lossy(&cs_bytes);
    let expected_sha256 = parse_sha256_for_asset(&cs_text, &exe_asset.name).ok_or_else(|| {
        DownloadApplyOutcome::Error(format!(
            "Checksum file '{}' did not contain a valid SHA-256 entry for '{}'.",
            cs_asset.name, exe_asset.name
        ))
    })?;

    verify_downloaded_file(&tmp_path, Some(&expected_sha256), &actual_sha256)
        .map_err(DownloadApplyOutcome::Error)?;

    let _ = tx.send(UpdaterEvent::ApplyingUpdate);
    ctx.request_repaint();

    swap_and_launch_updated_exe(&current_exe, &tmp_path).map_err(DownloadApplyOutcome::Error)?;
    guard.disarm();
    Ok(())
}

fn format_fs_permission_error(op: &str, err: std::io::Error) -> String {
    if err.kind() == std::io::ErrorKind::PermissionDenied {
        format!(
            "Cannot {op}: the Ekip folder appears write-protected (e.g., Program Files or Administrator-only). Use Open Release Page to update manually."
        )
    } else {
        format!("Failed to {op}: {err}")
    }
}

pub fn verify_downloaded_file(
    tmp_path: &Path,
    expected_sha256: Option<&str>,
    actual_sha256_hex: &str,
) -> Result<(), String> {
    let meta = fs::metadata(tmp_path)
        .map_err(|e| format!("Failed inspecting downloaded update: {e}"))?;
    if meta.len() < 64 {
        return Err("Downloaded update file is empty or truncated.".to_string());
    }

    let mut f =
        File::open(tmp_path).map_err(|e| format!("Failed opening downloaded update: {e}"))?;
    let mut magic = [0u8; 2];
    f.read_exact(&mut magic)
        .map_err(|e| format!("Failed reading downloaded executable header: {e}"))?;
    if magic != [b'M', b'Z'] {
        return Err("Downloaded file is not a valid Windows executable (missing PE header).".to_string());
    }

    let Some(expected) = expected_sha256 else {
        return Err("Missing SHA-256 checksum; refusing unverified self-update.".to_string());
    };
    if !actual_sha256_hex.eq_ignore_ascii_case(expected.trim()) {
        return Err(format!(
            "SHA-256 verification failed (expected {}, got {}). Update aborted for safety.",
            expected.trim(),
            actual_sha256_hex
        ));
    }

    Ok(())
}

pub fn swap_executable_files(current_exe: &Path, tmp_path: &Path) -> Result<PathBuf, String> {
    let old_path = old_exe_path(current_exe);
    if old_path.exists() {
        fs::remove_file(&old_path)
            .map_err(|e| format_fs_permission_error("remove older backup executable", e))?;
    }

    fs::rename(current_exe, &old_path)
        .map_err(|e| format_fs_permission_error("rename running executable", e))?;

    if let Err(err) = fs::rename(tmp_path, current_exe) {
        // Attempt rollback so user is never left without their executable
        let _ = fs::rename(&old_path, current_exe);
        return Err(format_fs_permission_error(
            "install updated executable into place",
            err,
        ));
    }

    Ok(old_path)
}

fn swap_and_launch_updated_exe(current_exe: &Path, tmp_path: &Path) -> Result<(), String> {
    let old_path = swap_executable_files(current_exe, tmp_path)?;

    if let Err(err) = std::process::Command::new(current_exe).spawn() {
        // Roll back swap if launching the new executable failed
        let _ = fs::rename(current_exe, tmp_path);
        let _ = fs::rename(&old_path, current_exe);
        return Err(format!(
            "Replaced executable, but failed launching updated version: {err}"
        ));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::digest::digest;

    #[test]
    fn semver_prerelease_comparison_accuracy() {
        let v_1_2_0_beta = parse_semver_tag("v1.2.0-beta").expect("1.2.0-beta");
        let v_1_2_1_beta = parse_semver_tag("1.2.1-beta").expect("1.2.1-beta");
        let v_1_2_0 = parse_semver_tag("v1.2.0").expect("1.2.0");
        let v_1_3_0_beta = parse_semver_tag("V1.3.0-beta").expect("1.3.0-beta");
        let v_1_4_0_beta = parse_semver_tag("v1.4.0-beta").expect("1.4.0-beta");
        let v_1_5_0 = parse_semver_tag("v1.5.0").expect("1.5.0");

        // Standard SemVer 2.0 ordering: pre-release precedes its own final release,
        // while higher patch/minor takes precedence over lower patch/minor.
        assert!(v_1_2_0_beta < v_1_2_0);
        assert!(v_1_2_0 < v_1_2_1_beta);
        assert!(v_1_2_1_beta < v_1_3_0_beta);
        assert!(v_1_2_0_beta < v_1_2_1_beta);
        assert!(v_1_4_0_beta < v_1_5_0);
        assert!(v_1_3_0_beta < v_1_5_0);
    }

    #[test]
    fn select_highest_non_draft_release_parses_assets_and_checksums() {
        let json = br#"[
            {
                "tag_name": "v9.9.9",
                "name": "Draft release",
                "body": "should be skipped",
                "draft": true,
                "prerelease": false,
                "html_url": "https://github.com/Yasin-Az/Ekip/releases/tag/v9.9.9",
                "assets": [
                    {
                        "name": "Ekip.exe",
                        "browser_download_url": "https://github.com/Yasin-Az/Ekip/releases/download/v9.9.9/Ekip.exe",
                        "size": 100
                    }
                ]
            },
            {
                "tag_name": "v3.0.0",
                "name": "Android only release",
                "body": "should be skipped on Windows",
                "draft": false,
                "prerelease": false,
                "html_url": "https://github.com/Yasin-Az/Ekip/releases/tag/v3.0.0",
                "assets": [
                    {
                        "name": "Ekip-android.apk",
                        "browser_download_url": "https://github.com/Yasin-Az/Ekip/releases/download/v3.0.0/Ekip-android.apk",
                        "size": 12000000
                    }
                ]
            },
            {
                "tag_name": "v2.5.0-beta.1",
                "name": "Pre-release",
                "body": "should be skipped",
                "draft": false,
                "prerelease": true,
                "html_url": "https://github.com/Yasin-Az/Ekip/releases/tag/v2.5.0-beta.1",
                "assets": [
                    {
                        "name": "Ekip.exe",
                        "browser_download_url": "https://github.com/Yasin-Az/Ekip/releases/download/v2.5.0-beta.1/Ekip.exe",
                        "size": 24000000
                    }
                ]
            },
            {
                "tag_name": "not-semver",
                "draft": false,
                "prerelease": false,
                "html_url": "https://github.com/Yasin-Az/Ekip/releases/tag/not-semver",
                "assets": []
            },
            {
                "tag_name": "v1.8.0",
                "name": "Ekip v1.8.0",
                "body": "Old release",
                "draft": false,
                "prerelease": false,
                "html_url": "https://github.com/Yasin-Az/Ekip/releases/tag/v1.8.0",
                "assets": [
                    {
                        "name": "Ekip.exe",
                        "browser_download_url": "https://github.com/Yasin-Az/Ekip/releases/download/v1.8.0/Ekip.exe",
                        "size": 20000000
                    }
                ]
            },
            {
                "tag_name": "v1.9.0",
                "name": "Ekip v1.9.0",
                "body": "- Feature A\n- Fix B",
                "draft": false,
                "prerelease": false,
                "html_url": "https://github.com/Yasin-Az/Ekip/releases/tag/v1.9.0",
                "assets": [
                    {
                        "name": "ekip.exe",
                        "browser_download_url": "https://github.com/Yasin-Az/Ekip/releases/download/v1.9.0/ekip.exe",
                        "size": 21000000
                    },
                    {
                        "name": "SHA256SUMS.txt",
                        "browser_download_url": "https://github.com/Yasin-Az/Ekip/releases/download/v1.9.0/SHA256SUMS.txt",
                        "size": 128
                    }
                ]
            }
        ]"#;

        let cur = Version::parse("1.8.0").unwrap();
        let outcome = select_update_from_releases_json(json, &cur).unwrap();
        let UpdateCheckOutcome::UpdateAvailable(rel) = outcome else {
            panic!("expected update available, got {outcome:?}");
        };
        assert_eq!(rel.tag_name, "v1.9.0");
        assert_eq!(rel.version, Version::parse("1.9.0").unwrap());
        assert_eq!(rel.exe_asset.as_ref().unwrap().name, "ekip.exe");
        assert_eq!(rel.checksum_asset.as_ref().unwrap().name, "SHA256SUMS.txt");

        let newer_cur = Version::parse("1.9.0").unwrap();
        assert!(matches!(
            select_update_from_releases_json(json, &newer_cur).unwrap(),
            UpdateCheckOutcome::UpToDate { .. }
        ));
    }

    #[test]
    fn allowed_https_hosts_and_blocks_http_or_unknown_hosts() {
        for allowed in [
            "https://api.github.com/repos/Yasin-Az/Ekip/releases",
            "https://github.com/Yasin-Az/Ekip/releases/download/v1.2.0-beta/Ekip-v1.2.0-beta.exe",
            "https://objects.githubusercontent.com/github-production-release-asset/foo.exe",
            "https://release-assets.githubusercontent.com/foo.exe",
            "https://github-releases.githubusercontent.com/foo.exe",
        ] {
            let u = Url::parse(allowed).unwrap();
            assert!(is_allowed_update_url(&u), "should allow {allowed}");
        }

        for blocked in [
            "http://github.com/Yasin-Az/Ekip/releases",
            "http://objects.githubusercontent.com/foo.exe",
            "https://evil.example.com/Ekip.exe",
            "https://github.com.evil.example/Ekip.exe",
            "https://github.com/OtherUser/OtherRepo/releases/download/v2.0.0/Ekip.exe",
            "https://github.com/Yasin-Az/EkipEvil/releases/download/v2.0.0/Ekip.exe",
            "https://api.github.com/repos/OtherUser/OtherRepo/releases",
            "https://github.com:8443/Yasin-Az/Ekip/releases/download/v2.0.0/Ekip.exe",
            "https://api.github.com:8080/repos/Yasin-Az/Ekip/releases",
            "https://objects.githubusercontent.com:9443/foo.exe",
            "https://github.com/Yasin-Az/Ekip/%2e%2e/OtherUser/OtherRepo/releases",
            "https://api.github.com/repos/Yasin-Az/Ekip/%2E%2E/OtherUser/OtherRepo/releases",
            "https://github.com/Yasin-Az/Ekip/releases/download/v2.0.0/%2e/Ekip.exe",
        ] {
            assert!(!is_allowed_update_url_str(blocked), "should block str {blocked}");
            let u = Url::parse(blocked).unwrap();
            // Url::parse normalizes standalone `/%2e/` before exposing `url.path()`; all other
            // cases (ports, traversal outside repo prefix) must also fail on the parsed Url.
            if !blocked.contains("/%2e/") {
                assert!(!is_allowed_update_url(&u), "should block parsed {blocked}");
            }
        }

        // Invalid html_url from tampered API JSON must fall back to canonical releases_page_url()
        let bad_html_json = br#"[{
            "tag_name": "v2.0.0",
            "draft": false,
            "prerelease": false,
            "html_url": "file:///C:/Windows/System32/cmd.exe",
            "assets": [
                {
                    "name": "Ekip.exe",
                    "browser_download_url": "https://github.com/Yasin-Az/Ekip/releases/download/v2.0.0/Ekip.exe",
                    "size": 100
                }
            ]
        }]"#;
        let UpdateCheckOutcome::UpdateAvailable(rel) =
            select_update_from_releases_json(bad_html_json, &Version::parse("1.9.0").unwrap()).unwrap()
        else {
            panic!("expected update available");
        };
        assert_eq!(rel.html_url, releases_page_url());
        assert!(is_allowed_update_url_str(&rel.html_url));
    }

    #[test]
    fn checksum_parser_handles_sha256sums_and_single_file() {
        let sum_a = "a".repeat(64);
        let sum_b = "B".repeat(64);
        let multi = format!(
            "# comment\n{sum_a}  Ekip-v1.2.1-beta.exe\n{sum_b} *other-file.zip\n"
        );
        assert_eq!(
            parse_sha256_for_asset(&multi, "ekip-v1.2.1-beta.exe"),
            Some(sum_a.clone())
        );
        assert_eq!(parse_sha256_for_asset(&multi, "missing.exe"), None);

        let single_bare = format!("{sum_a}\n");
        assert_eq!(
            parse_sha256_for_asset(&single_bare, "Ekip-v1.2.1-beta.exe"),
            Some(sum_a.clone())
        );

        let v2_multi = format!(
            "{sum_a}  Ekip.exe\n{sum_b}  Ekip-v2.0.0-arm64.apk\n"
        );
        assert_eq!(
            parse_sha256_for_asset(&v2_multi, "Ekip.exe"),
            Some("a".repeat(64))
        );
        assert_eq!(
            parse_sha256_for_asset(&v2_multi, "Ekip-v2.0.0-arm64.apk"),
            Some("b".repeat(64))
        );
    }

    #[test]
    fn pe_header_sha256_verification_and_safe_swap() {
        let dir = std::env::temp_dir().join(format!("ekip_updater_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let bad_file = dir.join("bad.tmp");
        fs::write(&bad_file, vec![0x00; 128]).unwrap();
        let bad_err = verify_downloaded_file(&bad_file, Some(&"0".repeat(64)), &"0".repeat(64)).unwrap_err();
        assert!(bad_err.contains("PE header"));

        let mut pe_bytes = vec![0x90u8; 128];
        pe_bytes[0] = b'M';
        pe_bytes[1] = b'Z';
        let actual_hex = hex_encode_lower(digest(&SHA256, &pe_bytes).as_ref());
        let tmp_exe = dir.join("ekip_update.tmp");
        fs::write(&tmp_exe, &pe_bytes).unwrap();

        let missing_err = verify_downloaded_file(&tmp_exe, None, &actual_hex).unwrap_err();
        assert!(missing_err.contains("Missing SHA-256 checksum"));

        let hash_err =
            verify_downloaded_file(&tmp_exe, Some(&"f".repeat(64)), &actual_hex).unwrap_err();
        assert!(hash_err.contains("SHA-256 verification failed"));

        verify_downloaded_file(&tmp_exe, Some(&actual_hex), &actual_hex).unwrap();

        let cur_exe = dir.join("Ekip-v1.2.1-beta.exe");
        fs::write(&cur_exe, b"MZ_old_binary_content").unwrap();
        let old = swap_executable_files(&cur_exe, &tmp_exe).unwrap();
        assert_eq!(old, dir.join("Ekip-v1.2.1-beta.exe.old"));
        assert_eq!(fs::read(&cur_exe).unwrap(), pe_bytes);
        assert_eq!(fs::read(&old).unwrap(), b"MZ_old_binary_content");
        assert!(!tmp_exe.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    #[ignore = "live network check against api.github.com"]
    async fn live_github_releases_api_check_and_parse() {
        let baseline = Version::parse("1.0.0-beta").unwrap();
        let outcome = check_github_releases_at(&releases_api_url(), &baseline)
            .await
            .expect("live GitHub releases API check should succeed");
        match outcome {
            UpdateCheckOutcome::UpdateAvailable(rel) => {
                println!(
                    "LIVE_GITHUB_RELEASE tag={} version={} exe={:?} url={}",
                    rel.tag_name,
                    rel.version,
                    rel.exe_asset.as_ref().map(|a| (&a.name, a.size)),
                    rel.html_url
                );
                assert!(rel.version >= Version::parse("1.2.0-beta").unwrap());
            }
            other => panic!("expected release >= 1.2.0-beta, got {other:?}"),
        }
    }
}
