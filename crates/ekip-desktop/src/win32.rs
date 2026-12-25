/// Shared Win32 helpers isolated inside `ekip-desktop`:
/// - `ShellExecuteW` for safe URL opening without console flash
/// - `FlashWindowEx` for non-focus-stealing taskbar alerts
/// - `FindWindowW` lookup for the borderless Ekip window
pub fn capture_ekip_hwnd() -> Option<isize> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;
        let title: Vec<u16> = "Ekip — Private Voice & Text Chat\0".encode_utf16().collect();
        let hwnd = unsafe { FindWindowW(std::ptr::null(), title.as_ptr()) };
        if !hwnd.is_null() {
            return Some(hwnd as isize);
        }
        None
    }
    #[cfg(not(windows))]
    {
        None
    }
}

pub fn flash_taskbar_if_unfocused(ctx: &egui::Context, deafened: bool) {
    if deafened || ctx.input(|i| i.focused) {
        return;
    }
    #[cfg(windows)]
    {
        if let Some(hwnd_val) = capture_ekip_hwnd() {
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                FlashWindowEx, FLASHWINFO, FLASHW_TIMERNOFG, FLASHW_TRAY,
            };
            let info = FLASHWINFO {
                cbSize: std::mem::size_of::<FLASHWINFO>() as u32,
                hwnd: hwnd_val as windows_sys::Win32::Foundation::HWND,
                dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG,
                uCount: 3,
                dwTimeout: 0,
            };
            unsafe {
                FlashWindowEx(&info);
            }
        }
    }
}

/// Strict defense-in-depth URL validator enforced directly at the Win32 shell sink.
/// Permits only `http://` and `https://` URLs with a non-empty host and blocks control
/// characters, whitespace, quotes, angle brackets, and backslashes (preventing UNC paths,
/// non-HTTP(S) schemes, and argument injection).
pub fn is_safe_http_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let rest = if let Some(r) = lower.strip_prefix("https://") {
        r
    } else if let Some(r) = lower.strip_prefix("http://") {
        r
    } else {
        return false;
    };
    if rest.is_empty() {
        return false;
    }
    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    if host_end == 0 {
        return false;
    }
    !url.chars().any(|c| {
        c.is_whitespace() || c.is_control() || matches!(c, '"' | '\'' | '<' | '>' | '\\')
    })
}

pub fn open_url_safely(url: &str) {
    if !is_safe_http_url(url) {
        return;
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        let op: Vec<u16> = "open\0".encode_utf16().collect();
        let target: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                op.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            );
        }
    }
    #[cfg(not(windows))]
    {
        let _ = url;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_sink_accepts_http_https_and_blocks_unsafe_schemes_unc_and_controls() {
        assert!(is_safe_http_url("https://github.com/Yasin-Az/Ekip"));
        assert!(is_safe_http_url("http://example.com/path?a=1"));
        assert!(!is_safe_http_url("file:///C:/Windows/System32/cmd.exe"));
        assert!(!is_safe_http_url(r"\\evil-server\share\payload.exe"));
        assert!(!is_safe_http_url("https://evil.com\\path"));
        assert!(!is_safe_http_url("ms-msdt:/id"));
        assert!(!is_safe_http_url("https://example.com\nfoo"));
        assert!(!is_safe_http_url("https://bad url.com"));
        assert!(!is_safe_http_url("https://example.com\" --arg"));
        assert!(!is_safe_http_url("https://"));
    }
}
