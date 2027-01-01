//! 监听地址 CIDR 子网掩码解析、双栈绑定规划与来源 IP 放行判断。

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// 单个 IPv4 或 IPv6 CIDR 网段（已按前缀长度掩码归一化网络位）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IpCidr {
    V4 { addr: u32, prefix: u8 },
    V6 { addr: u128, prefix: u8 },
}

/// 主机监听规则：兼容旧式单地址/主机名与逗号分隔 CIDR 列表。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostBindSpec {
    Legacy(String),
    Cidrs(Vec<IpCidr>),
}

/// 实际需要绑定的 IPv4 / IPv6 Socket 地址。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BindTargets {
    pub v4: Option<Ipv4Addr>,
    pub v6: Option<Ipv6Addr>,
}

/// 将 `::ffff:a.b.c.d` 折叠为原生 IPv4，保证双栈下 IPv4 CIDR 规则正常匹配。
pub fn to_canonical_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(v4) => IpAddr::V4(v4),
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                IpAddr::V4(mapped)
            } else {
                IpAddr::V6(v6)
            }
        }
    }
}

impl IpCidr {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("CIDR entry is empty".to_string());
        }
        let (addr_part, prefix_part) = match trimmed.split_once('/') {
            Some((a, p)) => (a.trim(), Some(p.trim())),
            None => (trimmed, None),
        };
        let addr_literal = addr_part
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .unwrap_or(addr_part);

        if let Ok(v4) = addr_literal.parse::<Ipv4Addr>() {
            let prefix = match prefix_part {
                Some(p) => p
                    .parse::<u8>()
                    .map_err(|_| format!("invalid IPv4 prefix in '{trimmed}'"))?,
                None => 32,
            };
            if prefix > 32 {
                return Err(format!("IPv4 prefix out of range in '{trimmed}'"));
            }
            let mask = if prefix == 0 {
                0
            } else {
                u32::MAX << (32 - prefix)
            };
            return Ok(Self::V4 {
                addr: u32::from(v4) & mask,
                prefix,
            });
        }

        if let Ok(v6) = addr_literal.parse::<Ipv6Addr>() {
            let prefix = match prefix_part {
                Some(p) => p
                    .parse::<u8>()
                    .map_err(|_| format!("invalid IPv6 prefix in '{trimmed}'"))?,
                None => 128,
            };
            if prefix > 128 {
                return Err(format!("IPv6 prefix out of range in '{trimmed}'"));
            }
            let mask = if prefix == 0 {
                0
            } else {
                u128::MAX << (128 - prefix)
            };
            return Ok(Self::V6 {
                addr: u128::from(v6) & mask,
                prefix,
            });
        }

        Err(format!("invalid IP or CIDR '{trimmed}'"))
    }

    pub fn is_v4(self) -> bool {
        matches!(self, Self::V4 { .. })
    }

    pub fn contains(self, ip: IpAddr) -> bool {
        let canonical = to_canonical_ip(ip);
        match (self, canonical) {
            (Self::V4 { addr, prefix }, IpAddr::V4(v4)) => {
                if prefix == 0 {
                    return true;
                }
                let mask = u32::MAX << (32 - prefix);
                (u32::from(v4) & mask) == addr
            }
            (Self::V6 { addr, prefix }, IpAddr::V6(v6)) => {
                if prefix == 0 {
                    return true;
                }
                let mask = u128::MAX << (128 - prefix);
                (u128::from(v6) & mask) == addr
            }
            _ => false,
        }
    }

    pub fn is_loopback(self) -> bool {
        match self {
            Self::V4 { addr, prefix } => prefix >= 8 && (addr >> 24) == 127,
            Self::V6 { addr, prefix } => prefix == 128 && addr == 1,
        }
    }

    pub fn single_v4(self) -> Option<Ipv4Addr> {
        match self {
            Self::V4 { addr, prefix: 32 } => Some(Ipv4Addr::from(addr)),
            _ => None,
        }
    }

    pub fn single_v6(self) -> Option<Ipv6Addr> {
        match self {
            Self::V6 { addr, prefix: 128 } => Some(Ipv6Addr::from(addr)),
            _ => None,
        }
    }
}

impl fmt::Display for IpCidr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::V4 { addr, prefix } => write!(f, "{}/{prefix}", Ipv4Addr::from(addr)),
            Self::V6 { addr, prefix } => write!(f, "{}/{prefix}", Ipv6Addr::from(addr)),
        }
    }
}

impl HostBindSpec {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.len() > 512 || trimmed.contains('\\') {
            return Err("listen address is empty or invalid".to_string());
        }
        if trimmed.contains(',') || trimmed.contains('/') {
            let mut cidrs = Vec::new();
            for part in trimmed.split(',') {
                let item = part.trim();
                if item.is_empty() {
                    continue;
                }
                let cidr = IpCidr::parse(item)?;
                if !cidrs.contains(&cidr) {
                    cidrs.push(cidr);
                }
            }
            if cidrs.is_empty() {
                return Err("listen address is empty or invalid".to_string());
            }
            return Ok(Self::Cidrs(cidrs));
        }
        if trimmed.chars().any(char::is_whitespace) {
            return Err("listen address is empty or invalid".to_string());
        }
        Ok(Self::Legacy(trimmed.to_string()))
    }

    pub fn is_loopback_only(&self) -> bool {
        match self {
            Self::Legacy(host) => {
                if host.eq_ignore_ascii_case("localhost") {
                    return true;
                }
                let literal = host
                    .strip_prefix('[')
                    .and_then(|rest| rest.strip_suffix(']'))
                    .unwrap_or(host);
                literal.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
            }
            Self::Cidrs(cidrs) => !cidrs.is_empty() && cidrs.iter().all(|c| c.is_loopback()),
        }
    }

    pub fn has_cidr_filter(&self) -> bool {
        matches!(self, Self::Cidrs(_))
    }

    pub fn cidrs(&self) -> Option<&[IpCidr]> {
        match self {
            Self::Cidrs(list) => Some(list.as_slice()),
            Self::Legacy(_) => None,
        }
    }

    pub fn allows_ip(&self, ip: IpAddr) -> bool {
        match self {
            Self::Legacy(_) => true,
            Self::Cidrs(cidrs) => cidrs.iter().any(|c| c.contains(ip)),
        }
    }

    pub fn is_unspecified_legacy(&self) -> bool {
        matches!(self, Self::Legacy(h) if matches!(h.as_str(), "0.0.0.0" | "::" | "[::]"))
    }

    /// 归一化字符串：CIDR 模式下裸 IPv4 默认补 `/32`、裸 IPv6 默认补 `/128`。
    pub fn canonical_string(&self) -> String {
        match self {
            Self::Legacy(h) => h.clone(),
            Self::Cidrs(cidrs) => cidrs
                .iter()
                .map(|c| c.to_string())
                .collect::<Vec<_>>()
                .join(","),
        }
    }

    /// 根据规则推导需绑定的 IPv4 / IPv6 Socket 地址；`None` 表示无需监听该协议族。
    pub fn bind_targets(&self) -> BindTargets {
        match self {
            Self::Legacy(host) => {
                if host == "0.0.0.0" || host == "::" || host == "[::]" {
                    return BindTargets {
                        v4: Some(Ipv4Addr::UNSPECIFIED),
                        v6: Some(Ipv6Addr::UNSPECIFIED),
                    };
                }
                let literal = host
                    .strip_prefix('[')
                    .and_then(|s| s.strip_suffix(']'))
                    .unwrap_or(host);
                match literal.parse::<IpAddr>() {
                    Ok(IpAddr::V4(v4)) => BindTargets {
                        v4: Some(v4),
                        v6: None,
                    },
                    Ok(IpAddr::V6(v6)) => BindTargets {
                        v4: None,
                        v6: Some(v6),
                    },
                    Err(_) => BindTargets { v4: None, v6: None },
                }
            }
            Self::Cidrs(cidrs) => {
                let v4_list: Vec<IpCidr> = cidrs.iter().copied().filter(|c| c.is_v4()).collect();
                let v6_list: Vec<IpCidr> = cidrs.iter().copied().filter(|c| !c.is_v4()).collect();
                let v4 = if v4_list.is_empty() {
                    None
                } else if v4_list.len() == 1 {
                    Some(v4_list[0].single_v4().unwrap_or(Ipv4Addr::UNSPECIFIED))
                } else {
                    Some(Ipv4Addr::UNSPECIFIED)
                };
                let v6 = if v6_list.is_empty() {
                    None
                } else if v6_list.len() == 1 {
                    Some(v6_list[0].single_v6().unwrap_or(Ipv6Addr::UNSPECIFIED))
                } else {
                    Some(Ipv6Addr::UNSPECIFIED)
                };
                BindTargets { v4, v6 }
            }
        }
    }
}

/// 生成供 HTTP 中间件读取的来源 IP 放行列表；仅 CIDR 列表启用来源校验。
pub fn compile_allowlist(host: &str) -> Option<Vec<IpCidr>> {
    match HostBindSpec::parse(host) {
        Ok(HostBindSpec::Cidrs(cidrs)) => Some(cidrs),
        _ => None,
    }
}

/// 子网掩码字符串（如 `255.255.255.0`）转换为 CIDR 前缀长度（如 `24`）。
pub fn ipv4_mask_to_prefix(mask: Ipv4Addr) -> Option<u8> {
    let bits = u32::from(mask);
    let ones = bits.leading_ones() as u8;
    let reconstructed = if ones == 0 {
        0
    } else {
        u32::MAX << (32 - ones)
    };
    (bits == reconstructed).then_some(ones)
}

/// 判断给定 IPv4 是否为其所在子网的定向广播地址（例如 `/24` 的 `.255`）。
pub fn is_ipv4_subnet_broadcast(ip: Ipv4Addr, prefix: u8) -> bool {
    if prefix >= 31 {
        return false;
    }
    let mask = if prefix == 0 {
        0
    } else {
        u32::MAX << (32 - prefix)
    };
    let val = u32::from(ip);
    val == (val | !mask)
}

/// 请求扩展中携带的对端真实 IP（已折叠 IPv4-mapped IPv6）。
#[derive(Debug, Clone, Copy)]
pub struct PeerIp(pub IpAddr);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cidr_list_and_matches_canonical_ips() {
        let spec =
            HostBindSpec::parse("127.0.0.1/32, 192.168.0.0/16, 10.0.0.5, fc00::/7, ::1").unwrap();
        assert!(spec.has_cidr_filter());
        assert!(!spec.is_loopback_only());
        assert_eq!(
            spec.canonical_string(),
            "127.0.0.1/32,192.168.0.0/16,10.0.0.5/32,fc00::/7,::1/128"
        );
        assert!(spec.allows_ip("127.0.0.1".parse().unwrap()));
        assert!(spec.allows_ip("192.168.5.42".parse().unwrap()));
        assert!(spec.allows_ip("10.0.0.5".parse().unwrap()));
        assert!(!spec.allows_ip("10.0.0.6".parse().unwrap()));
        assert!(spec.allows_ip("::ffff:192.168.5.42".parse().unwrap()));
        assert!(spec.allows_ip("fd12:3456::1".parse().unwrap()));
        assert!(spec.allows_ip("::1".parse().unwrap()));
        assert!(!spec.allows_ip("2409:8a55::1".parse().unwrap()));
    }

    #[test]
    fn detects_loopback_only_specs() {
        for raw in [
            "127.0.0.1",
            "localhost",
            "::1",
            "[::1]",
            "127.0.0.1/32",
            "127.0.0.0/8,::1/128",
        ] {
            let spec = HostBindSpec::parse(raw).unwrap();
            assert!(spec.is_loopback_only(), "{raw} should be loopback-only");
        }
        for raw in [
            "0.0.0.0",
            "0.0.0.0/0",
            "192.168.0.0/16",
            "127.0.0.1/32,::/0",
        ] {
            let spec = HostBindSpec::parse(raw).unwrap();
            assert!(
                !spec.is_loopback_only(),
                "{raw} should not be loopback-only"
            );
        }
    }

    #[test]
    fn rejects_invalid_cidr_entries() {
        assert!(HostBindSpec::parse("").is_err());
        assert!(HostBindSpec::parse("192.168.1.0/33").is_err());
        assert!(HostBindSpec::parse("fc00::/129").is_err());
        assert!(HostBindSpec::parse("not-an-ip/24").is_err());
        assert!(HostBindSpec::parse(" , ").is_err());
    }

    #[test]
    fn filters_subnet_broadcast_addresses() {
        assert_eq!(
            ipv4_mask_to_prefix("255.255.255.0".parse().unwrap()),
            Some(24)
        );
        assert_eq!(
            ipv4_mask_to_prefix("255.255.0.0".parse().unwrap()),
            Some(16)
        );
        assert_eq!(ipv4_mask_to_prefix("255.0.255.0".parse().unwrap()), None);
        assert!(is_ipv4_subnet_broadcast(
            "10.126.126.255".parse().unwrap(),
            24
        ));
        assert!(!is_ipv4_subnet_broadcast(
            "10.126.126.50".parse().unwrap(),
            24
        ));
        assert!(!is_ipv4_subnet_broadcast(
            "10.126.126.255".parse().unwrap(),
            16
        ));
        assert!(is_ipv4_subnet_broadcast(
            "10.126.255.255".parse().unwrap(),
            16
        ));
    }

    #[test]
    fn bind_targets_cover_single_and_dual_stack() {
        let single_v4 = HostBindSpec::parse("127.0.0.1/32").unwrap().bind_targets();
        assert_eq!(single_v4.v4, Some(Ipv4Addr::LOCALHOST));
        assert_eq!(single_v4.v6, None);

        let lan_v4 = HostBindSpec::parse("192.168.0.0/16")
            .unwrap()
            .bind_targets();
        assert_eq!(lan_v4.v4, Some(Ipv4Addr::UNSPECIFIED));
        assert_eq!(lan_v4.v6, None);

        let dual = HostBindSpec::parse("0.0.0.0/0,::/0")
            .unwrap()
            .bind_targets();
        assert_eq!(dual.v4, Some(Ipv4Addr::UNSPECIFIED));
        assert_eq!(dual.v6, Some(Ipv6Addr::UNSPECIFIED));
    }
}
