//! Shared outbound network & SSRF enforcement backed by `[security.network]`.
//!
//! Enforces scheme allowlisting (`http`/`https`), metadata hostname & IP denylists
//! (AWS/Azure/GCP/Alibaba Cloud metadata endpoints cannot be disabled by any policy),
//! policy-governed local/private/link-local/CGNAT checks, and DNS pinning with
//! empty/mixed-address rejection to prevent DNS-rebinding TOCTOU attacks.

use std::net::{IpAddr, SocketAddr};

use jeikcode_config::security::{EffectiveNetworkPolicy, NetworkPolicyConfig};
use url::Url;

const BLOCKED_METADATA_HOSTS: &[&str] =
    &["metadata.google.internal", "metadata.goog", "instance-data"];

/// Normalize a URL host string by removing IPv6 brackets and trailing DNS root dots.
pub fn normalize_host(host: &str) -> &str {
    host.trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
}

/// Validate scheme (`http`/`https`), non-empty host, cloud metadata hostnames, and
/// literal IP addresses against `policy`. Returns the normalized `url::Url`.
pub fn validate_url(raw: &str, policy: &EffectiveNetworkPolicy) -> Result<Url, String> {
    let parsed = Url::parse(raw.trim()).map_err(|e| format!("invalid URL: {e}"))?;
    validate_parsed_url(&parsed, policy)?;
    Ok(parsed)
}

/// Validate an already-parsed `url::Url` against scheme, metadata hostname, and
/// literal IP rules.
pub fn validate_parsed_url(url: &Url, policy: &EffectiveNetworkPolicy) -> Result<(), String> {
    match url.scheme() {
        "http" | "https" => {}
        other => {
            return Err(format!(
                "scheme `{other}` not allowed — only http and https URLs are permitted"
            ));
        }
    }
    let raw_host = url
        .host_str()
        .ok_or_else(|| format!("URL has no host: {url}"))?;
    let clean_host = normalize_host(raw_host);
    if clean_host.is_empty() {
        return Err(format!("URL has an empty host: {url}"));
    }
    let lower_host = clean_host.to_ascii_lowercase();
    if BLOCKED_METADATA_HOSTS
        .iter()
        .any(|blocked| lower_host == *blocked || lower_host.ends_with(&format!(".{blocked}")))
    {
        return Err(format!("blocked cloud metadata host `{clean_host}`"));
    }
    if let Ok(ip) = clean_host.parse::<IpAddr>() {
        check_ip_allowed(ip, policy)?;
        check_scheme_for_ip(url, ip, policy)?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum ParsedCidr {
    V4 { net: u32, mask: u32 },
    V6 { net: u128, mask: u128 },
}

fn parse_cidr(raw: &str) -> Option<ParsedCidr> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (addr_raw, prefix_opt) = match trimmed.split_once('/') {
        Some((a, p)) => {
            if p.contains('/') {
                return None;
            }
            let prefix: u8 = p.trim().parse().ok()?;
            (a, Some(prefix))
        }
        None => (trimmed, None),
    };
    let clean = addr_raw
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']');
    match clean.parse::<IpAddr>().ok()? {
        IpAddr::V4(v4) => {
            let prefix = prefix_opt.unwrap_or(32);
            if prefix > 32 {
                return None;
            }
            let mask = if prefix == 0 {
                0
            } else {
                !0u32 << (32 - prefix)
            };
            let bits = u32::from(v4);
            Some(ParsedCidr::V4 {
                net: bits & mask,
                mask,
            })
        }
        IpAddr::V6(v6) => {
            let prefix = prefix_opt.unwrap_or(128);
            if prefix > 128 {
                return None;
            }
            let mask = if prefix == 0 {
                0
            } else {
                !0u128 << (128 - prefix)
            };
            let bits = u128::from(v6);
            Some(ParsedCidr::V6 {
                net: bits & mask,
                mask,
            })
        }
    }
}

fn ip_in_whitelist(ip: IpAddr, whitelist: &[String]) -> bool {
    whitelist.iter().any(|entry| match parse_cidr(entry) {
        Some(ParsedCidr::V4 { net, mask }) => match ip {
            IpAddr::V4(v4) => (u32::from(v4) & mask) == net,
            IpAddr::V6(v6) => v6
                .to_ipv4_mapped()
                .or_else(|| v6.to_ipv4())
                .is_some_and(|v4| (u32::from(v4) & mask) == net),
        },
        Some(ParsedCidr::V6 { net, mask }) => match ip {
            IpAddr::V6(v6) => (u128::from(v6) & mask) == net,
            IpAddr::V4(_) => false,
        },
        None => false,
    })
}

/// Check whether `ip` is permitted under `policy`.
///
/// Cloud metadata IPs (`169.254.169.254`, `169.254.170.2`, `100.100.100.200`,
/// `fd00:ec2::254`) and non-unicast/reserved ranges (`0.0.0.0/8`, `240.0.0.0/4`,
/// broadcast, multicast, unspecified) are ALWAYS blocked regardless of policy flags
/// or CIDR whitelist entries.
pub fn check_ip_allowed(ip: IpAddr, policy: &EffectiveNetworkPolicy) -> Result<(), String> {
    let reject = |cat: &str| {
        Err(format!(
            "refusing to connect to {ip} ({cat}) — SSRF protection"
        ))
    };
    let whitelisted = || policy.allow_whitelist && ip_in_whitelist(ip, &policy.whitelist);
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            if is_unconditional_metadata_v4(o) {
                return reject("cloud metadata IP");
            }
            if v4.is_broadcast() {
                return reject("broadcast");
            }
            if v4.is_multicast() {
                return reject("multicast");
            }
            if v4.is_unspecified() {
                return reject("unspecified 0.0.0.0");
            }
            if o[0] == 0 {
                return reject("reserved 0.0.0.0/8");
            }
            if o[0] >= 240 {
                return reject("reserved 240.0.0.0/4");
            }
            if v4.is_loopback() {
                if !policy.allow_loopback && !whitelisted() {
                    return reject("loopback 127.0.0.0/8");
                }
                return Ok(());
            }
            if v4.is_private() {
                if !policy.allow_private && !whitelisted() {
                    return reject("private network");
                }
                return Ok(());
            }
            if v4.is_link_local() {
                if !policy.allow_link_local && !whitelisted() {
                    return reject("link-local 169.254.0.0/16");
                }
                return Ok(());
            }
            if o[0] == 100 && (o[1] & 0xc0) == 64 {
                if !policy.allow_cgnat && !whitelisted() {
                    return reject("CGNAT 100.64.0.0/10");
                }
                return Ok(());
            }
            Ok(())
        }
        IpAddr::V6(v6) => {
            // Check native IPv6 classes BEFORE unwrapping `to_ipv4()` so `::1` is
            // evaluated as IPv6 loopback rather than `0.0.0.1` (`0.0.0.0/8`).
            if v6.is_loopback() {
                if !policy.allow_loopback && !whitelisted() {
                    return reject("loopback ::1");
                }
                return Ok(());
            }
            if v6.is_unspecified() {
                return reject("unspecified ::");
            }
            if v6.is_multicast() {
                return reject("multicast");
            }
            let segs = v6.segments();
            if segs == [0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254] {
                return reject("cloud metadata IPv6");
            }
            if (segs[0] & 0xfe00) == 0xfc00 {
                if !policy.allow_private && !whitelisted() {
                    return reject("unique-local fc00::/7");
                }
                return Ok(());
            }
            if (segs[0] & 0xffc0) == 0xfe80 {
                if !policy.allow_link_local && !whitelisted() {
                    return reject("link-local fe80::/10");
                }
                return Ok(());
            }
            // Unwrap both IPv4-mapped (`::ffff:a.b.c.d`) and IPv4-compatible
            // (`::a.b.c.d`) addresses after native v6 checks.
            if let Some(embedded) = v6.to_ipv4_mapped().or_else(|| v6.to_ipv4()) {
                return check_ip_allowed(IpAddr::V4(embedded), policy);
            }
            Ok(())
        }
    }
}

fn is_unconditional_metadata_v4(o: [u8; 4]) -> bool {
    matches!(
        o,
        // AWS / GCP / Azure IMDS
        [169, 254, 169, 254]
            // AWS ECS task metadata
            | [169, 254, 170, 2]
            // Alibaba Cloud ECS metadata
            | [100, 100, 100, 200]
    )
}

/// Return true if `ip` belongs to a non-public / intranet / special-purpose address range
/// (loopback, RFC1918/ULA private, link-local, CGNAT, metadata, unspecified, reserved, broadcast, multicast).
pub fn is_non_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            is_unconditional_metadata_v4(o)
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.is_unspecified()
                || o[0] == 0
                || o[0] >= 240
                || v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || (o[0] == 100 && (o[1] & 0xc0) == 64)
        }
        IpAddr::V6(v6) => {
            let segs = v6.segments();
            if v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || segs == [0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254]
                || (segs[0] & 0xfe00) == 0xfc00
                || (segs[0] & 0xffc0) == 0xfe80
            {
                return true;
            }
            if let Some(embedded) = v6.to_ipv4_mapped().or_else(|| v6.to_ipv4()) {
                return is_non_public_ip(IpAddr::V4(embedded));
            }
            false
        }
    }
}

fn check_scheme_for_ip(
    url: &Url,
    ip: IpAddr,
    policy: &EffectiveNetworkPolicy,
) -> Result<(), String> {
    let non_public = is_non_public_ip(ip);
    if policy.require_intranet_https && non_public && url.scheme() != "https" {
        return Err(format!(
            "refusing plain `{}` request to intranet target {ip} — policy requires https://",
            url.scheme()
        ));
    }
    if policy.require_public_https && !non_public && url.scheme() != "https" {
        return Err(format!(
            "refusing plain `{}` request to public target {ip} — policy requires https://",
            url.scheme()
        ));
    }
    Ok(())
}

/// Validated outbound connection target including optional DNS pinning and intranet TLS policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinningOutcome {
    pub dns_pin: Option<(String, Vec<SocketAddr>)>,
    /// True only when all validated target IPs are intranet addresses, the URL scheme is
    /// `https`, and `policy.allow_intranet_self_signed` permits self-signed/IP certificates.
    pub allow_self_signed_tls: bool,
    /// True when the validated target is a non-public intranet IP (literal or resolved).
    pub is_intranet: bool,
}

/// Validate the URL's host, enforce scheme rules (e.g. intranet HTTPS), and compute DNS pinning
/// and per-target intranet TLS verification overrides.
pub async fn validate_and_pin_target(
    url: &Url,
    policy: &EffectiveNetworkPolicy,
) -> Result<PinningOutcome, String> {
    validate_parsed_url(url, policy)?;
    let raw_host = url
        .host_str()
        .ok_or_else(|| format!("URL has no host: {url}"))?;
    let clean_host = normalize_host(raw_host);
    if let Ok(ip) = clean_host.parse::<IpAddr>() {
        check_ip_allowed(ip, policy)?;
        check_scheme_for_ip(url, ip, policy)?;
        let is_intranet = is_non_public_ip(ip);
        let allow_self_signed_tls =
            policy.allow_intranet_self_signed && is_intranet && url.scheme() == "https";
        return Ok(PinningOutcome {
            dns_pin: None,
            allow_self_signed_tls,
            is_intranet,
        });
    }
    let port = url.port_or_known_default().unwrap_or(80);
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((clean_host, port))
        .await
        .map_err(|e| format!("DNS resolution failed for `{clean_host}`: {e}"))?
        .collect();
    let pinned = validate_resolved_addrs(clean_host, addrs, policy)?;
    for addr in &pinned {
        check_scheme_for_ip(url, addr.ip(), policy)?;
    }
    let all_intranet = !pinned.is_empty() && pinned.iter().all(|addr| is_non_public_ip(addr.ip()));
    let allow_self_signed_tls =
        policy.allow_intranet_self_signed && all_intranet && url.scheme() == "https";
    Ok(PinningOutcome {
        dns_pin: Some((clean_host.to_string(), pinned)),
        allow_self_signed_tls,
        is_intranet: all_intranet,
    })
}

/// Validate the URL's host and return DNS pinning info `Some((clean_host, addrs))` for
/// hostnames, or `None` for literal IP hosts (which need no DNS pinning).
///
/// Rejects empty DNS resolution results and rejects the host if ANY resolved address
/// violates `policy`.
pub async fn validate_and_pin_host(
    url: &Url,
    policy: &EffectiveNetworkPolicy,
) -> Result<Option<(String, Vec<SocketAddr>)>, String> {
    validate_and_pin_target(url, policy)
        .await
        .map(|outcome| outcome.dns_pin)
}

/// Pure helper to validate resolved socket addresses (rejects empty and mixed-safe sets).
pub fn validate_resolved_addrs(
    host: &str,
    addrs: Vec<SocketAddr>,
    policy: &EffectiveNetworkPolicy,
) -> Result<Vec<SocketAddr>, String> {
    if addrs.is_empty() {
        return Err(format!("DNS returned no addresses for `{host}`"));
    }
    for addr in &addrs {
        check_ip_allowed(addr.ip(), policy)?;
    }
    Ok(addrs)
}

/// Load the configured effective policy for `web_fetch` (`strict` by default).
pub fn effective_web_fetch_policy() -> EffectiveNetworkPolicy {
    let path = jeikcode_config::config::Config::default_path();
    jeikcode_config::config::Config::load(&path)
        .map(|cfg| cfg.security.network.web_fetch.effective())
        .unwrap_or_else(|_| NetworkPolicyConfig::strict_default().effective())
}

/// Load the configured effective policy for `upstream_models` (`local` by default).
pub fn effective_upstream_models_policy(
    config: &jeikcode_config::config::Config,
) -> EffectiveNetworkPolicy {
    config.security.network.upstream_models.effective()
}

#[cfg(test)]
mod tests {
    use super::*;
    use jeikcode_config::security::NetworkSecurityMode;

    fn strict() -> EffectiveNetworkPolicy {
        NetworkPolicyConfig::strict_default().effective()
    }

    fn local() -> EffectiveNetworkPolicy {
        NetworkPolicyConfig::local_default().effective()
    }

    fn intranet_https() -> EffectiveNetworkPolicy {
        NetworkPolicyConfig::intranet_https_default().effective()
    }

    #[test]
    fn strict_blocks_loopback_private_cgnat_and_metadata() {
        let p = strict();
        for addr in [
            "127.0.0.1",
            "10.0.0.1",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "100.100.100.200",
            "::1",
            "fc00::1",
            "fe80::1",
            "fd00:ec2::254",
            "::ffff:127.0.0.1",
            "::127.0.0.1",
            "::ffff:100.100.100.200",
            "::169.254.169.254",
        ] {
            assert!(
                check_ip_allowed(addr.parse().unwrap(), &p).is_err(),
                "strict should block {addr}"
            );
        }
        assert!(check_ip_allowed("1.1.1.1".parse().unwrap(), &p).is_ok());
        assert!(check_ip_allowed("2606:4700:4700::1111".parse().unwrap(), &p).is_ok());
    }

    #[test]
    fn local_allows_loopback_private_and_non_metadata_cgnat_but_always_blocks_metadata() {
        let p = local();
        for allowed in [
            "127.0.0.1",
            "::1",
            "10.0.0.5",
            "192.168.1.50",
            "fc00::1",
            "100.64.0.5",
            "::ffff:127.0.0.1",
            "::127.0.0.1",
        ] {
            assert!(
                check_ip_allowed(allowed.parse().unwrap(), &p).is_ok(),
                "local should allow {allowed}"
            );
        }
        for blocked in [
            "169.254.169.254",
            "169.254.170.2",
            "100.100.100.200",
            "::ffff:100.100.100.200",
            "::100.100.100.200",
            "fd00:ec2::254",
            "169.254.1.1",
            "fe80::1",
            "0.0.0.0",
        ] {
            assert!(
                check_ip_allowed(blocked.parse().unwrap(), &p).is_err(),
                "local must still block {blocked}"
            );
        }
    }

    #[test]
    fn custom_allow_link_local_and_cgnat_never_unblock_metadata() {
        let p = NetworkPolicyConfig {
            mode: NetworkSecurityMode::Custom,
            allow_loopback: true,
            allow_private: true,
            allow_link_local: true,
            allow_cgnat: true,
            allow_whitelist: false,
            whitelist: Vec::new(),
            require_intranet_https: false,
            require_public_https: false,
        }
        .effective();
        assert!(check_ip_allowed("169.254.1.2".parse().unwrap(), &p).is_ok());
        assert!(check_ip_allowed("100.64.0.1".parse().unwrap(), &p).is_ok());
        assert!(check_ip_allowed("169.254.169.254".parse().unwrap(), &p).is_err());
        assert!(check_ip_allowed("169.254.170.2".parse().unwrap(), &p).is_err());
        assert!(check_ip_allowed("100.100.100.200".parse().unwrap(), &p).is_err());
        assert!(check_ip_allowed("::ffff:100.100.100.200".parse().unwrap(), &p).is_err());
        assert!(check_ip_allowed("fd00:ec2::254".parse().unwrap(), &p).is_err());
    }

    #[test]
    fn custom_whitelist_cidrs_allow_specific_ranges_without_unblocking_metadata() {
        let p = NetworkPolicyConfig {
            mode: NetworkSecurityMode::Custom,
            allow_loopback: false,
            allow_private: false,
            allow_link_local: false,
            allow_cgnat: false,
            allow_whitelist: true,
            whitelist: vec![
                "192.168.1.5".into(),
                "10.0.0.0/8".into(),
                "172.16.0.0/16".into(),
                "169.254.0.0/16".into(),
                "::1".into(),
            ],
            require_intranet_https: false,
            require_public_https: false,
        }
        .effective();
        assert!(check_ip_allowed("192.168.1.5".parse().unwrap(), &p).is_ok());
        assert!(check_ip_allowed("192.168.1.6".parse().unwrap(), &p).is_err());
        assert!(check_ip_allowed("10.12.34.56".parse().unwrap(), &p).is_ok());
        assert!(check_ip_allowed("172.16.5.4".parse().unwrap(), &p).is_ok());
        assert!(check_ip_allowed("172.17.0.1".parse().unwrap(), &p).is_err());
        assert!(check_ip_allowed("169.254.1.2".parse().unwrap(), &p).is_ok());
        assert!(check_ip_allowed("::1".parse().unwrap(), &p).is_ok());
        // Cloud metadata remains unconditionally blocked even if included in a whitelist range.
        assert!(check_ip_allowed("169.254.169.254".parse().unwrap(), &p).is_err());
        assert!(check_ip_allowed("100.100.100.200".parse().unwrap(), &p).is_err());
        assert!(check_ip_allowed("fd00:ec2::254".parse().unwrap(), &p).is_err());
    }

    #[test]
    fn validate_url_handles_ipv6_brackets_and_metadata_hostnames() {
        assert!(validate_url("http://[::1]:11434/v1", &local()).is_ok());
        assert!(validate_url("http://[::1]:11434/v1", &strict()).is_err());
        assert!(validate_url(
            "http://metadata.google.internal/computeMetadata/v1",
            &local()
        )
        .is_err());
        assert!(validate_url("http://metadata.google.internal./", &local()).is_err());
        assert!(validate_url("http://metadata.goog/", &local()).is_err());
        assert!(validate_url("http://instance-data/", &local()).is_err());
        assert!(validate_url("file:///etc/passwd", &local()).is_err());
    }

    #[test]
    fn validate_resolved_addrs_rejects_empty_and_mixed_unsafe() {
        assert!(validate_resolved_addrs("example.com", vec![], &strict()).is_err());
        let mixed = vec![
            "1.1.1.1:443".parse().unwrap(),
            "100.100.100.200:443".parse().unwrap(),
        ];
        assert!(validate_resolved_addrs("example.com", mixed, &local()).is_err());
    }

    #[tokio::test]
    async fn intranet_https_blocks_plain_http_intranet_allows_https_with_self_signed_flag() {
        let policy = intranet_https();
        // Public endpoints allow both HTTP and HTTPS without bypassing TLS CA verification.
        assert!(validate_url("http://example.com", &policy).is_ok());
        assert!(validate_url("https://example.com", &policy).is_ok());
        let public_ip_url = Url::parse("https://1.1.1.1/").unwrap();
        let public_outcome = validate_and_pin_target(&public_ip_url, &policy)
            .await
            .unwrap();
        assert!(!public_outcome.is_intranet);
        assert!(!public_outcome.allow_self_signed_tls);

        // Plain HTTP to intranet targets is rejected.
        for plain in [
            "http://127.0.0.1:11434/v1",
            "http://192.168.1.50/v1",
            "http://10.0.0.5/api",
            "http://100.64.0.5:8080/",
            "http://[::1]:11434/v1",
        ] {
            assert!(
                validate_url(plain, &policy).is_err(),
                "intranet_https must reject plain HTTP intranet target {plain}"
            );
        }

        // Plain HTTP to a hostname resolving to loopback is also rejected at DNS pin time.
        let localhost_http = Url::parse("http://localhost:11434/v1").unwrap();
        assert!(validate_and_pin_target(&localhost_http, &policy)
            .await
            .is_err());

        // HTTPS to intranet targets succeeds with allow_self_signed_tls enabled.
        for https_target in [
            "https://127.0.0.1:11434/v1",
            "https://192.168.1.50/v1",
            "https://10.0.0.5/api",
            "https://100.64.0.5:8080/",
            "https://[::1]:11434/v1",
        ] {
            let u = Url::parse(https_target).unwrap();
            let outcome = validate_and_pin_target(&u, &policy)
                .await
                .unwrap_or_else(|e| panic!("expected {https_target} to be allowed: {e}"));
            assert!(outcome.is_intranet);
            assert!(outcome.allow_self_signed_tls);
        }

        // Link-local & cloud metadata remain blocked even over HTTPS.
        assert!(validate_url("https://169.254.169.254/latest", &policy).is_err());
        assert!(validate_url("https://169.254.1.1/", &policy).is_err());
        assert!(validate_url("https://[fe80::1]/", &policy).is_err());
        assert!(validate_url("https://metadata.google.internal/", &policy).is_err());
    }

    #[tokio::test]
    async fn custom_require_public_https_and_intranet_https_enforce_independently() {
        // Custom with public HTTPS enforced, intranet HTTP still allowed.
        let pub_https = NetworkPolicyConfig {
            mode: NetworkSecurityMode::Custom,
            allow_loopback: true,
            allow_private: true,
            allow_link_local: false,
            allow_cgnat: false,
            allow_whitelist: false,
            whitelist: Vec::new(),
            require_intranet_https: false,
            require_public_https: true,
        }
        .effective();

        assert!(validate_url("http://1.1.1.1/api", &pub_https).is_err());
        assert!(validate_url("http://[::ffff:1.1.1.1]/api", &pub_https).is_err());
        let pub_outcome =
            validate_and_pin_target(&Url::parse("https://1.1.1.1/").unwrap(), &pub_https)
                .await
                .unwrap();
        assert!(!pub_outcome.is_intranet);
        assert!(!pub_outcome.allow_self_signed_tls);

        let local_outcome = validate_and_pin_target(
            &Url::parse("http://127.0.0.1:11434/v1").unwrap(),
            &pub_https,
        )
        .await
        .unwrap();
        assert!(local_outcome.is_intranet);
        assert!(!local_outcome.allow_self_signed_tls);

        // Custom with both intranet HTTPS & public HTTPS enforced.
        let both_https = NetworkPolicyConfig {
            mode: NetworkSecurityMode::Custom,
            allow_loopback: true,
            allow_private: true,
            allow_link_local: false,
            allow_cgnat: false,
            allow_whitelist: false,
            whitelist: Vec::new(),
            require_intranet_https: true,
            require_public_https: true,
        }
        .effective();

        assert!(validate_url("http://127.0.0.1:11434/v1", &both_https).is_err());
        assert!(validate_url("http://1.1.1.1/api", &both_https).is_err());
        let local_https = validate_and_pin_target(
            &Url::parse("https://127.0.0.1:11434/v1").unwrap(),
            &both_https,
        )
        .await
        .unwrap();
        assert!(local_https.is_intranet);
        assert!(local_https.allow_self_signed_tls);
        let pub_https_out =
            validate_and_pin_target(&Url::parse("https://1.1.1.1/").unwrap(), &both_https)
                .await
                .unwrap();
        assert!(!pub_https_out.is_intranet);
        assert!(!pub_https_out.allow_self_signed_tls);

        // Custom mixed DNS result stays CA-strict on HTTPS and rejects HTTP when either rule applies.
        let mixed = vec![
            "1.1.1.1:80".parse().unwrap(),
            "192.168.1.5:80".parse().unwrap(),
        ];
        assert!(validate_resolved_addrs("dual.example", mixed, &both_https).is_ok());
    }
}
