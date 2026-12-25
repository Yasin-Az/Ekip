use std::str::FromStr;
use std::time::Duration;

use anyhow::{Context, Result};
use iroh::endpoint::{presets, PortmapperConfig, QuicTransportConfig};
use iroh::{Endpoint, RelayMode, RelayUrl, SecretKey};

/// Neutral opaque ALPN identifier containing no plaintext application or cipher names.
pub const EKIP_ALPN: &[u8] = b"rt/2";

#[derive(Debug, Clone)]
pub enum EndpointProfile {
    Production {
        custom_relay_url: Option<String>,
        relay_only: bool,
    },
    LocalOnly,
}

pub async fn build_ekip_endpoint(
    secret_key: SecretKey,
    profile: EndpointProfile,
) -> Result<Endpoint> {
    let transport = QuicTransportConfig::builder()
        .datagram_receive_buffer_size(Some(65_536))
        .datagram_send_buffer_size(65_536)
        .keep_alive_interval(Duration::from_secs(5))
        .build();

    let mut builder = match &profile {
        EndpointProfile::Production { .. } => Endpoint::builder(presets::N0),
        EndpointProfile::LocalOnly => Endpoint::builder(presets::Minimal),
    };

    builder = builder
        .secret_key(secret_key)
        .alpns(vec![EKIP_ALPN.to_vec()])
        .transport_config(transport);

    match profile {
        EndpointProfile::Production {
            custom_relay_url,
            relay_only,
        } => {
            if let Some(raw) = custom_relay_url {
                let trimmed = raw.trim();
                if !trimmed.is_empty() {
                    let relay_url =
                        RelayUrl::from_str(trimmed).context("Invalid custom relay URL")?;
                    // Clear public n0 DNS/Pkarr address lookup so private custom relays
                    // never publish EndpointIds or relay URLs to `dns.iroh.link`.
                    builder = builder
                        .clear_address_lookup()
                        .relay_mode(RelayMode::custom([relay_url]));
                }
            }
            if relay_only {
                // Disable direct IP/UDP transports and UPnP/NAT-PMP portmapper while keeping
                // the configured RelayMode active so peer IPs are never exposed directly.
                builder = builder
                    .clear_ip_transports()
                    .portmapper_config(PortmapperConfig::Disabled);
            }
        }
        EndpointProfile::LocalOnly => {
            builder = builder
                .clear_ip_transports()
                .bind_addr("127.0.0.1:0")
                .context("bind loopback IPv4")?
                .relay_mode(RelayMode::Disabled)
                .portmapper_config(PortmapperConfig::Disabled);
        }
    }

    let ep = builder.bind().await.context("bind iroh endpoint")?;
    Ok(ep)
}
