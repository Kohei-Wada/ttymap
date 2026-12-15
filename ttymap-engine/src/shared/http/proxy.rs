//! Proxy selection from the environment.
//!
//! The rules match what reqwest (through hyper-util) did before the
//! switch to ureq, and what `docs/usage.md` documents: `HTTP_PROXY`
//! for `http://` URLs, `HTTPS_PROXY` for `https://` URLs, `ALL_PROXY`
//! for either when the specific one is unset, and `NO_PROXY` as a list
//! of hosts, domains (with their subdomains) and IP ranges reached
//! directly. ureq's own `Proxy::try_from_env` uses one proxy for every
//! scheme and matches `NO_PROXY` domains exactly, so it isn't used.

use std::net::IpAddr;

use ureq::Proxy;
use ureq::http::Uri;

#[derive(Clone, Default)]
pub(super) struct Proxies {
    http: Option<Proxy>,
    https: Option<Proxy>,
    no: NoProxy,
}

impl Proxies {
    pub(super) fn from_env() -> Self {
        Self::from_vars(|name| std::env::var(name).ok())
    }

    fn from_vars(var: impl Fn(&str) -> Option<String>) -> Self {
        // hyper-util ignores proxy variables under CGI, where
        // `HTTP_PROXY` can be set by a request's `Proxy:` header.
        if var("REQUEST_METHOD").is_some() {
            return Self::default();
        }
        let first = |names: [&str; 2]| names.iter().find_map(|n| var(n)).unwrap_or_default();
        let all = parse_proxy(&first(["ALL_PROXY", "all_proxy"]));
        Self {
            http: parse_proxy(&first(["HTTP_PROXY", "http_proxy"])).or_else(|| all.clone()),
            https: parse_proxy(&first(["HTTPS_PROXY", "https_proxy"])).or(all),
            no: NoProxy::parse(&first(["NO_PROXY", "no_proxy"])),
        }
    }

    /// The proxy to send `url` through, or `None` to connect directly.
    pub(super) fn for_url(&self, url: &str) -> Option<Proxy> {
        let uri: Uri = url.parse().ok()?;
        if self.no.contains(uri.host()?) {
            return None;
        }
        match uri.scheme_str() {
            Some("http") => self.http.clone(),
            Some("https") => self.https.clone(),
            _ => None,
        }
    }
}

fn parse_proxy(value: &str) -> Option<Proxy> {
    let uri: Uri = value.parse().ok()?;
    uri.authority()?;
    match uri.scheme_str() {
        None | Some("http" | "https" | "socks4" | "socks4a" | "socks5" | "socks5h") => {
            Proxy::new(value).ok()
        }
        _ => None,
    }
}

#[derive(Clone, Default)]
struct NoProxy {
    nets: Vec<(IpAddr, u8)>,
    domains: Vec<String>,
}

impl NoProxy {
    fn parse(list: &str) -> Self {
        let mut out = Self::default();
        for part in list.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            match parse_net(part) {
                Some(net) => out.nets.push(net),
                None => out.domains.push(part.to_owned()),
            }
        }
        out
    }

    fn contains(&self, host: &str) -> bool {
        let host = host
            .strip_prefix('[')
            .and_then(|h| h.strip_suffix(']'))
            .unwrap_or(host);
        match host.parse::<IpAddr>() {
            Ok(ip) => self.nets.iter().any(|&(net, len)| in_net(ip, net, len)),
            Err(_) => self.domains.iter().any(|d| domain_matches(d, host)),
        }
    }
}

fn parse_net(s: &str) -> Option<(IpAddr, u8)> {
    let (addr, len) = match s.split_once('/') {
        Some((addr, len)) => (addr.parse::<IpAddr>().ok()?, Some(len.parse::<u8>().ok()?)),
        None => (s.parse::<IpAddr>().ok()?, None),
    };
    let max = if addr.is_ipv4() { 32 } else { 128 };
    let len = len.unwrap_or(max);
    (len <= max).then_some((addr, len))
}

fn in_net(ip: IpAddr, net: IpAddr, len: u8) -> bool {
    let (ip, net, bits) = match (ip, net) {
        (IpAddr::V4(a), IpAddr::V4(b)) => (u32::from(a) as u128, u32::from(b) as u128, 32),
        (IpAddr::V6(a), IpAddr::V6(b)) => (u128::from(a), u128::from(b), 128),
        _ => return false,
    };
    let shift = bits - u32::from(len);
    shift >= 128 || (ip >> shift) == (net >> shift)
}

/// curl's `NO_PROXY` domain rule, as hyper-util has it: `d` matches
/// itself and its subdomains, with or without a leading dot; `*`
/// matches every name.
fn domain_matches(d: &str, host: &str) -> bool {
    if d == "*" {
        return true;
    }
    let bare = d.strip_prefix('.').unwrap_or(d);
    if bare.eq_ignore_ascii_case(host) {
        return true;
    }
    host.len() > bare.len()
        && host.as_bytes()[host.len() - bare.len() - 1] == b'.'
        && host[host.len() - bare.len()..].eq_ignore_ascii_case(bare)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proxies(vars: &[(&str, &str)]) -> Proxies {
        Proxies::from_vars(|name| {
            vars.iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| v.to_string())
        })
    }

    fn via(p: &Proxies, url: &str) -> Option<String> {
        p.for_url(url).map(|p| p.uri().to_string())
    }

    #[test]
    fn scheme_specific_variables_win_over_all_proxy() {
        let p = proxies(&[("HTTP_PROXY", "http://h:1"), ("ALL_PROXY", "socks5h://a:2")]);
        assert_eq!(via(&p, "http://x.org/").as_deref(), Some("http://h:1/"));
        assert_eq!(via(&p, "https://x.org/").as_deref(), Some("socks5h://a:2/"));
    }

    #[test]
    fn http_proxy_alone_leaves_https_direct() {
        let p = proxies(&[("http_proxy", "h:3128")]);
        assert!(via(&p, "http://x.org/").is_some());
        assert_eq!(via(&p, "https://x.org/"), None);
    }

    #[test]
    fn uppercase_wins_over_lowercase() {
        let p = proxies(&[
            ("HTTPS_PROXY", "http://up:1"),
            ("https_proxy", "http://low:2"),
        ]);
        assert_eq!(via(&p, "https://x.org/").as_deref(), Some("http://up:1/"));
    }

    #[test]
    fn unusable_values_are_ignored() {
        let p = proxies(&[("HTTPS_PROXY", "ftp://p:1"), ("ALL_PROXY", "not a uri")]);
        assert_eq!(via(&p, "https://x.org/"), None);
    }

    #[test]
    fn cgi_ignores_proxy_variables() {
        let p = proxies(&[("REQUEST_METHOD", "GET"), ("ALL_PROXY", "http://p:1")]);
        assert_eq!(via(&p, "https://x.org/"), None);
    }

    #[test]
    fn no_proxy_domain_covers_subdomains() {
        let p = proxies(&[
            ("ALL_PROXY", "http://p:1"),
            ("NO_PROXY", "openfreemap.org, .example.com"),
        ]);
        assert_eq!(via(&p, "https://tiles.openfreemap.org/planet"), None);
        assert_eq!(via(&p, "https://OpenFreeMap.org/"), None);
        assert_eq!(via(&p, "https://example.com/"), None);
        assert_eq!(via(&p, "https://a.b.example.com/"), None);
        assert!(via(&p, "https://notopenfreemap.org/").is_some());
    }

    #[test]
    fn no_proxy_ip_ranges() {
        let p = proxies(&[
            ("ALL_PROXY", "http://p:1"),
            ("NO_PROXY", "192.168.1.0/24, 10.0.0.1, ::1"),
        ]);
        assert_eq!(via(&p, "http://192.168.1.42/"), None);
        assert_eq!(via(&p, "http://10.0.0.1:8080/"), None);
        assert_eq!(via(&p, "http://[::1]/"), None);
        assert!(via(&p, "http://192.168.2.1/").is_some());
        assert!(via(&p, "http://10.0.0.2/").is_some());
    }

    #[test]
    fn no_proxy_star_matches_names_only() {
        let p = proxies(&[("ALL_PROXY", "http://p:1"), ("NO_PROXY", "*")]);
        assert_eq!(via(&p, "https://x.org/"), None);
        assert!(via(&p, "http://127.0.0.1/").is_some());
    }
}
