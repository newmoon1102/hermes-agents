//! Base-URL validation and endpoint joining (SSRF stance, T2 §6.5).

use crate::error::{err, CmdResult};
use crate::model::ErrorCode;
use url::{Host, Url};

pub fn is_loopback_host(u: &Url) -> bool {
    match u.host() {
        Some(Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(ip)) => ip == std::net::Ipv4Addr::LOCALHOST,
        Some(Host::Ipv6(ip)) => ip == std::net::Ipv6Addr::LOCALHOST,
        None => false,
    }
}

/// Scheme http/https, no userinfo, no path beyond `/`, no query/fragment; loopback unless allow_remote,
/// and remote hosts must use https.
pub fn validate_base_url(raw: &str, allow_remote: bool) -> CmdResult<Url> {
    let u = Url::parse(raw.trim()).map_err(|e| err(ErrorCode::EConfig, format!("invalid URL: {e}")).with_detail(raw.to_string()))?;
    let deny = |m: &str| Err(err(ErrorCode::EUrlNotAllowed, m.to_string()).with_detail(raw.to_string()));
    if u.scheme() != "http" && u.scheme() != "https" {
        return deny("URL scheme must be http or https");
    }
    if !u.username().is_empty() || u.password().is_some() {
        return deny("URL must not contain user info");
    }
    if u.path() != "/" && !u.path().is_empty() {
        return deny("URL must not contain a path");
    }
    if u.query().is_some() || u.fragment().is_some() {
        return deny("URL must not contain a query or fragment");
    }
    if u.host().is_none() {
        return deny("URL has no host");
    }
    if !is_loopback_host(&u) {
        if !allow_remote {
            return deny("only loopback hosts (127.0.0.1, ::1, localhost) are allowed unless allowRemote is on");
        }
        if u.scheme() != "https" {
            return deny("remote hosts require https");
        }
    }
    Ok(u)
}

pub fn validate_endpoint_path(p: &str) -> CmdResult<()> {
    if !p.starts_with('/') || p.contains("://") || p.contains("..") || p.contains('\\') || p.contains('?') || p.contains('#') {
        return Err(err(ErrorCode::EConfig, "invalid endpoint path").with_detail(p.to_string()));
    }
    Ok(())
}

/// Percent-encode one path segment (everything except RFC 3986 unreserved characters).
pub fn encode_segment(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Join an endpoint path (optionally with `{id}`) onto the base origin; the origin must not change.
pub fn join(base: &Url, path: &str, id: Option<&str>) -> CmdResult<Url> {
    validate_endpoint_path(path)?;
    let p = match id {
        Some(id) => {
            // "." and ".." survive percent-encoding (unreserved) and would be normalized away by the
            // URL join, redirecting the request to another endpoint on the same origin.
            if id.is_empty() || id == "." || id == ".." {
                return Err(err(ErrorCode::EConfig, "invalid id: empty, '.' and '..' are not allowed").with_detail(id.to_string()));
            }
            path.replace("{id}", &encode_segment(id))
        }
        None => path.to_string(),
    };
    let u = base.join(&p).map_err(|e| err(ErrorCode::EConfig, format!("cannot join endpoint: {e}")))?;
    if u.origin() != base.origin() {
        return Err(err(ErrorCode::EUrlNotAllowed, "endpoint changes the configured origin"));
    }
    Ok(u)
}
