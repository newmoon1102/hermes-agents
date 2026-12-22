//! `web_fetch`: SSRF-guarded HTTPS GET with a size cap, content-type allow-list and HTML-to-text.
//!
//! Guard (contract section 4): https only, no userinfo, no IP-literal host, no `localhost`/`.local`/
//! `.internal`/`.localhost` names, and EVERY resolved address must be public (not loopback, private,
//! link-local incl. cloud metadata, CGNAT, unspecified, multicast, or an IPv4-mapped/embedded form of those).
//! The connection is pinned to the validated addresses (`resolve_to_addrs`), so a second DNS answer
//! (rebinding) cannot swap the target. Redirects are followed by hand (max 3) and each hop is
//! re-validated. No cookies and no `Authorization` header are ever sent.
//!
//! Proxy note: the client uses the environment proxy like the rest of the app. Behind a proxy the
//! pin only affects the local connection; the proxy resolves the name itself, so its own policy applies there.

use crate::error::{err, CmdResult};
use crate::model::{CommandError, ErrorCode};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use url::{Host, Url};

pub const FETCH_TIMEOUT: Duration = Duration::from_secs(20);
pub const MAX_BODY_BYTES: usize = 200 * 1024;
pub const MAX_REDIRECTS: usize = 3;

// ---------------------------------------------------------------- address classification

fn forbidden_v4(a: Ipv4Addr) -> bool {
    let o = a.octets();
    a.is_loopback()
        || a.is_private()
        || a.is_link_local()
        || a.is_unspecified()
        || a.is_multicast() // 224.0.0.0/4
        || a.is_broadcast()
        || o[0] == 0 // 0.0.0.0/8 "this network"
        || (o[0] == 100 && (o[1] & 0xC0) == 64) // 100.64.0.0/10 CGNAT
        || (o[0] == 192 && o[1] == 0 && o[2] == 0) // 192.0.0.0/24 IETF protocol assignments
        || (o[0] == 192 && o[1] == 0 && o[2] == 2) // 192.0.2.0/24 TEST-NET-1
        || (o[0] == 192 && o[1] == 88 && o[2] == 99) // 192.88.99.0/24 6to4 relay anycast
        || (o[0] == 198 && (o[1] & 0xFE) == 18) // 198.18.0.0/15 benchmarking
        || (o[0] == 198 && o[1] == 51 && o[2] == 100) // 198.51.100.0/24 TEST-NET-2
        || (o[0] == 203 && o[1] == 0 && o[2] == 113) // 203.0.113.0/24 TEST-NET-3
        || o[0] >= 240 // 240.0.0.0/4 reserved
}

fn forbidden_v6(a: Ipv6Addr) -> bool {
    if a.is_loopback() || a.is_unspecified() || a.is_multicast() {
        return true; // ::1, ::, ff00::/8
    }
    let s = a.segments();
    if (s[0] & 0xFE00) == 0xFC00 || (s[0] & 0xFFC0) == 0xFE80 || (s[0] & 0xFFC0) == 0xFEC0 {
        return true; // fc00::/7 unique local, fe80::/10 link-local, fec0::/10 site-local (deprecated)
    }
    if s[0] == 0x2001 && s[1] == 0x0DB8 {
        return true; // 2001:db8::/32 documentation
    }
    if s[0] == 0x2001 && s[1] == 0 {
        return true; // 2001::/32 Teredo (embeds a server and client address)
    }
    if s[0] == 0x2002 {
        return true; // 2002::/16 6to4 (embeds an IPv4 address that could be 127.0.0.1 or the metadata address)
    }
    if s[0] == 0x0064 && s[1] == 0xFF9B && s[2] == 1 {
        return true; // 64:ff9b:1::/48 local-use NAT64
    }
    // IPv4-embedded: mapped (::ffff:a.b.c.d), compatible (::a.b.c.d, all refused) and NAT64 (64:ff9b::/96).
    let embedded = |hi: u16, lo: u16| Ipv4Addr::new((hi >> 8) as u8, hi as u8, (lo >> 8) as u8, lo as u8);
    if s[0..5] == [0, 0, 0, 0, 0] {
        if s[5] == 0xFFFF {
            return forbidden_v4(embedded(s[6], s[7]));
        }
        if s[5] == 0 {
            return true;
        }
    }
    if s[0] == 0x0064 && s[1] == 0xFF9B && s[2..6] == [0, 0, 0, 0] {
        return forbidden_v4(embedded(s[6], s[7]));
    }
    false
}

/// True when connecting to `ip` could reach something that is not the public internet.
pub fn is_forbidden_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => forbidden_v4(a),
        IpAddr::V6(a) => forbidden_v6(a),
    }
}

// ---------------------------------------------------------------- target validation

/// A validated request target: the parsed URL and the addresses the connection must use.
#[derive(Debug, Clone)]
pub struct Target {
    pub url: Url,
    pub host: String,
    pub addrs: Vec<SocketAddr>,
}

/// DNS seam: all A/AAAA records of `host`. Tests pass a fake.
pub trait Resolve: Send + Sync {
    fn resolve(&self, host: &str) -> Result<Vec<IpAddr>, String>;
}

impl<F: Fn(&str) -> Result<Vec<IpAddr>, String> + Send + Sync> Resolve for F {
    fn resolve(&self, host: &str) -> Result<Vec<IpAddr>, String> {
        self(host)
    }
}

/// Resolver backed by the operating system.
pub struct SystemResolver;

impl Resolve for SystemResolver {
    fn resolve(&self, host: &str) -> Result<Vec<IpAddr>, String> {
        use std::net::ToSocketAddrs;
        (host, 443u16).to_socket_addrs().map(|it| it.map(|a| a.ip()).collect()).map_err(|e| e.to_string())
    }
}

fn denied(msg: impl Into<String>) -> CommandError {
    err(ErrorCode::EDenied, msg)
}

/// Host and userinfo rules shared by validation and tests: no userinfo, a domain name (no IP literal),
/// no local names. The host is normalised ONCE here (lowercase and punycode as the URL parser gives them,
/// one trailing dot removed) and written back into the URL, so the string used for DNS validation, for
/// the resolver pin and in the request URL is the same one. Returns the URL and that host.
pub fn normalise_url(mut url: Url) -> CmdResult<(Url, String)> {
    if !url.username().is_empty() || url.password().is_some() {
        return Err(denied("URLs with a user name or password are not allowed"));
    }
    let host = match url.host() {
        Some(Host::Domain(d)) => d.to_ascii_lowercase(),
        Some(_) => return Err(denied("IP addresses are not allowed; use a host name")),
        None => return Err(err(ErrorCode::EParse, "URL has no host")),
    };
    let host = host.strip_suffix('.').unwrap_or(&host).to_string();
    if host.is_empty() || host.ends_with('.') || host.contains("..") {
        return Err(denied("the host name is not valid"));
    }
    if host == "localhost" || [".local", ".internal", ".localhost"].iter().any(|s| host.ends_with(s)) {
        return Err(denied("local and internal host names are not allowed"));
    }
    if url.host_str() != Some(host.as_str()) {
        url.set_host(Some(&host)).map_err(|e| denied(format!("the host name is not valid: {e}")))?;
    }
    // The pin key and the request URL must agree exactly, otherwise the pin would be silently skipped.
    if url.host_str() != Some(host.as_str()) {
        return Err(denied("the host name is not in canonical form"));
    }
    Ok((url, host))
}

/// Everything that can be decided without DNS: scheme, userinfo, host shape. Returns the parsed URL
/// (host normalised, see [`normalise_url`]) and its host.
pub fn check_syntax(raw: &str) -> CmdResult<(Url, String)> {
    let url = Url::parse(raw.trim()).map_err(|e| err(ErrorCode::EParse, format!("invalid URL: {e}")))?;
    if url.scheme() != "https" {
        return Err(denied("only https:// URLs can be fetched"));
    }
    normalise_url(url)
}

/// Full validation: syntax, then resolve and require every address to be public. `resolver` is the DNS seam.
pub fn validate_target(raw: &str, resolver: &dyn Resolve) -> CmdResult<Target> {
    let (url, host) = check_syntax(raw)?;
    let ips = resolver.resolve(&host).map_err(|e| err(ErrorCode::EUnreachable, format!("cannot resolve {host}: {e}")))?;
    if ips.is_empty() {
        return Err(err(ErrorCode::EUnreachable, format!("{host} has no address records")));
    }
    if let Some(bad) = ips.iter().find(|ip| is_forbidden_ip(**ip)) {
        return Err(denied(format!("{host} resolves to a non-public address ({bad}); refusing to connect")));
    }
    let port = url.port_or_known_default().unwrap_or(443);
    let addrs = ips.into_iter().map(|ip| SocketAddr::new(ip, port)).collect();
    Ok(Target { url, host, addrs })
}

/// URL for the audit log: host + path only (no scheme credentials, query or fragment).
pub fn audit_url(raw: &str) -> String {
    match Url::parse(raw.trim()) {
        Ok(u) => {
            let host = u.host_str().unwrap_or("?");
            let port = u.port().map(|p| format!(":{p}")).unwrap_or_default();
            format!("{host}{port}{}", u.path())
        }
        Err(_) => "(unparseable url)".to_string(),
    }
}

// ---------------------------------------------------------------- fetcher

type CheckFn = dyn Fn(&str) -> CmdResult<Target> + Send + Sync;

/// The request engine. `production()` validates every hop with the SSRF guard; tests build one with
/// their own check (`with_check`) so redirects, size caps and content types can be exercised over plain http.
#[derive(Clone)]
pub struct Fetcher {
    check: Arc<CheckFn>,
}

#[derive(Debug, Clone)]
pub struct Fetched {
    pub final_url: String,
    pub status: u16,
    pub content_type: String,
    pub text: String,
    pub truncated: bool,
}

impl Fetcher {
    pub fn production() -> Fetcher {
        Fetcher {
            check: Arc::new(|raw: &str| {
                // DNS is blocking; the caller runs the fetch on a runtime that tolerates it (short, bounded by the overall timeout).
                validate_target(raw, &SystemResolver)
            }),
        }
    }

    /// Custom per-hop check (tests only; production code never calls this).
    #[doc(hidden)]
    pub fn with_check(check: impl Fn(&str) -> CmdResult<Target> + Send + Sync + 'static) -> Fetcher {
        Fetcher { check: Arc::new(check) }
    }

    pub async fn fetch(&self, raw: &str) -> CmdResult<Fetched> {
        match tokio::time::timeout(FETCH_TIMEOUT, self.fetch_inner(raw)).await {
            Ok(r) => r,
            Err(_) => Err(err(ErrorCode::ETimeout, "the fetch took longer than 20 seconds")),
        }
    }

    async fn fetch_inner(&self, raw: &str) -> CmdResult<Fetched> {
        let mut current = raw.trim().to_string();
        for hop in 0..=MAX_REDIRECTS {
            let check = self.check.clone();
            let c = current.clone();
            let target = tokio::task::spawn_blocking(move || check(&c)).await.map_err(|e| err(ErrorCode::EIo, format!("validation task failed: {e}")))??;
            if !target.addrs.is_empty() && target.url.host_str() != Some(target.host.as_str()) {
                // reqwest looks the pin up by the exact URL host; a mismatch would fall back to system DNS.
                return Err(err(ErrorCode::EDenied, "the pinned host does not match the request URL; refusing to connect"));
            }
            let mut b = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(FETCH_TIMEOUT).user_agent("hermes-local-agent/0.1");
            if !target.addrs.is_empty() {
                b = b.resolve_to_addrs(&target.host, &target.addrs);
            }
            let client = b.build().map_err(|e| err(ErrorCode::EHttp, format!("cannot build HTTP client: {e}")))?;
            let mut resp = client.get(target.url.clone()).header("Accept", "text/html,text/plain,application/json,application/xml;q=0.9,*/*;q=0.1").send().await.map_err(|e| {
                if e.is_timeout() {
                    err(ErrorCode::ETimeout, "the request timed out")
                } else {
                    err(ErrorCode::EUnreachable, format!("request failed: {}", e.without_url()))
                }
            })?;
            let status = resp.status();
            if status.is_redirection() {
                let loc = resp.headers().get(reqwest::header::LOCATION).and_then(|v| v.to_str().ok()).map(|s| s.to_string());
                let Some(loc) = loc else {
                    return Err(err(ErrorCode::EHttp, format!("redirect (status {}) without a Location header", status.as_u16())));
                };
                if hop == MAX_REDIRECTS {
                    return Err(err(ErrorCode::EHttp, format!("too many redirects (more than {MAX_REDIRECTS})")));
                }
                let next = target.url.join(&loc).map_err(|e| err(ErrorCode::EHttp, format!("bad redirect target: {e}")))?;
                current = next.to_string();
                continue;
            }
            let ctype = resp.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
            let mime = ctype.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
            if !allowed_content_type(&mime) {
                return Err(err(ErrorCode::EHttp, format!("unsupported content type '{}'; only text, JSON, XML and XHTML are fetched", if mime.is_empty() { "(none)" } else { &mime })));
            }
            let mut body: Vec<u8> = Vec::new();
            let mut truncated = false;
            while let Some(chunk) = resp.chunk().await.map_err(|e| err(ErrorCode::EUnreachable, format!("reading the response failed: {}", e.without_url())))? {
                if body.len() + chunk.len() > MAX_BODY_BYTES {
                    body.extend_from_slice(&chunk[..MAX_BODY_BYTES - body.len()]);
                    truncated = true;
                    break;
                }
                body.extend_from_slice(&chunk);
            }
            let raw_text = String::from_utf8_lossy(&body).to_string();
            let text = if mime == "text/html" || mime == "application/xhtml+xml" {
                // Linear and capped, but still off the async threads so Stop and the timeout stay responsive.
                tokio::task::spawn_blocking(move || html_to_text(&raw_text)).await.map_err(|e| err(ErrorCode::EIo, format!("HTML conversion failed: {e}")))?
            } else {
                raw_text
            };
            return Ok(Fetched { final_url: target.url.to_string(), status: status.as_u16(), content_type: mime, text, truncated });
        }
        Err(err(ErrorCode::EHttp, "too many redirects"))
    }
}

fn allowed_content_type(mime: &str) -> bool {
    mime.starts_with("text/") || matches!(mime, "application/json" | "application/xml" | "application/xhtml+xml") || mime.ends_with("+json") || mime.ends_with("+xml")
}

// ---------------------------------------------------------------- HTML -> text

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.as_bytes().iter().take(11).position(|b| *b == b';'); // bounded look-ahead: linear overall
        let decoded = end.and_then(|e| {
            let name = &rest[1..e];
            let ch = match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                n if n.starts_with("#x") || n.starts_with("#X") => u32::from_str_radix(&n[2..], 16).ok().and_then(char::from_u32),
                n if n.starts_with('#') => n[1..].parse::<u32>().ok().and_then(char::from_u32),
                _ => None,
            };
            ch.map(|c| (c, e))
        });
        match decoded {
            Some((c, e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

const BLOCK_TAGS: &[&str] = &["p", "div", "br", "li", "ul", "ol", "tr", "table", "section", "article", "header", "footer", "nav", "main", "h1", "h2", "h3", "h4", "h5", "h6", "pre", "blockquote", "hr", "title"];

/// Hard cap on the converted text (bytes). The input is capped at [`MAX_BODY_BYTES`], so this is only a guard.
pub const MAX_TEXT_BYTES: usize = 2 * MAX_BODY_BYTES;

/// Strip tags, scripts, styles and comments; keep block structure as line breaks; collapse whitespace.
/// Linear time: every `<` either starts a tag/comment/declaration (and everything scanned is consumed) or
/// is kept as text after looking at one character; the output stops growing at [`MAX_TEXT_BYTES`].
pub fn html_to_text(html: &str) -> String {
    let lower = html.to_ascii_lowercase(); // same byte length, so offsets line up
    let b = html.as_bytes();
    let mut raw = String::with_capacity(html.len() / 2);
    let mut i = 0;
    while i < b.len() && raw.len() < MAX_TEXT_BYTES {
        if b[i] != b'<' {
            // copy a run of text up to the next '<'
            let j = html[i..].find('<').map(|k| i + k).unwrap_or(b.len());
            // source line breaks are plain whitespace in HTML; only block tags create real line breaks
            for c in html[i..j].chars() {
                if raw.len() >= MAX_TEXT_BYTES {
                    break;
                }
                raw.push(if matches!(c, '\n' | '\r' | '\t') { ' ' } else { c });
            }
            i = j;
            continue;
        }
        if lower[i..].starts_with("<!--") {
            i = lower[i + 4..].find("-->").map(|k| i + 4 + k + 3).unwrap_or(b.len());
            continue;
        }
        let next = b.get(i + 1).copied().unwrap_or(0);
        let starts_tag = next.is_ascii_alphabetic() || (next == b'/' && b.get(i + 2).map(|c| c.is_ascii_alphabetic()).unwrap_or(false)) || next == b'!' || next == b'?';
        if !starts_tag {
            // a lone '<' that is not a tag: keep it as text
            raw.push('<');
            i += 1;
            continue;
        }
        // tag, declaration or processing instruction: find its end, honouring quoted attribute values
        let mut j = i + 1;
        let mut quote: Option<u8> = None;
        while j < b.len() {
            match (quote, b[j]) {
                (None, b'>') => break,
                (None, q @ (b'"' | b'\'')) => quote = Some(q),
                (Some(q), c) if c == q => quote = None,
                _ => {}
            }
            j += 1;
        }
        let inner = &lower[i + 1..j.min(b.len())];
        let name: String = inner.trim_start_matches('/').chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
        let closing = inner.starts_with('/');
        let after = (j + 1).min(b.len());
        if !closing && (name == "script" || name == "style") {
            let close = format!("</{name}");
            i = lower[after..].find(&close).map(|k| after + k).and_then(|p| lower[p..].find('>').map(|k| p + k + 1)).unwrap_or(b.len());
            continue;
        }
        if BLOCK_TAGS.contains(&name.as_str()) {
            raw.push('\n');
        } else if !name.is_empty() {
            raw.push(' ');
        } // `<!DOCTYPE ...>` and `<?...?>` produce no text
        i = after;
    }
    let decoded = decode_entities(&raw);
    // collapse whitespace: spaces/tabs inside a line, at most one blank line between paragraphs
    let mut out = String::new();
    let mut blank = 0;
    for line in decoded.lines() {
        let l = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if l.is_empty() {
            blank += 1;
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
            if blank > 0 {
                out.push('\n');
            }
        }
        blank = 0;
        out.push_str(&l);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ips(list: &[&str]) -> impl Fn(&str) -> Result<Vec<IpAddr>, String> + Send + Sync {
        let v: Vec<IpAddr> = list.iter().map(|s| s.parse().unwrap()).collect();
        move |_| Ok(v.clone())
    }

    #[test]
    fn validate_target_table() {
        let public = ips(&["93.184.216.34", "2606:2800:220:1::1"]);
        let ok = validate_target("https://example.com/a?b=1", &public).unwrap();
        assert_eq!(ok.host, "example.com");
        assert_eq!(ok.addrs.len(), 2);
        assert_eq!(ok.addrs[0].port(), 443);
        assert_eq!(validate_target("https://example.com:8443/", &public).unwrap().addrs[0].port(), 8443);

        // (url, resolver answer, why it must fail)
        let cases: &[(&str, &[&str], &str)] = &[
            ("https://a.example/", &["127.0.0.1"], "loopback v4"),
            ("https://a.example/", &["::1"], "loopback v6"),
            ("https://a.example/", &["10.1.2.3"], "private 10/8"),
            ("https://a.example/", &["172.16.0.1"], "private 172.16/12"),
            ("https://a.example/", &["172.31.255.255"], "private 172.31"),
            ("https://a.example/", &["192.168.1.1"], "private 192.168/16"),
            ("https://a.example/", &["fd12:3456::1"], "unique local fc00::/7"),
            ("https://a.example/", &["169.254.169.254"], "cloud metadata"),
            ("https://a.example/", &["169.254.0.5"], "link-local v4"),
            ("https://a.example/", &["fe80::1"], "link-local v6"),
            ("https://a.example/", &["100.64.0.1"], "CGNAT low"),
            ("https://a.example/", &["100.127.255.254"], "CGNAT high"),
            ("https://a.example/", &["0.0.0.0"], "unspecified v4"),
            ("https://a.example/", &["::"], "unspecified v6"),
            ("https://a.example/", &["224.0.0.1"], "multicast v4"),
            ("https://a.example/", &["ff02::1"], "multicast v6"),
            ("https://a.example/", &["::ffff:127.0.0.1"], "mapped loopback"),
            ("https://a.example/", &["::ffff:10.0.0.1"], "mapped private"),
            ("https://a.example/", &["::ffff:169.254.169.254"], "mapped metadata"),
            ("https://a.example/", &["64:ff9b::a00:1"], "NAT64 private"),
            ("https://a.example/", &["93.184.216.34", "10.0.0.7", "93.184.216.35"], "one bad record among good ones"),
            ("https://a.example/", &[], "no records"),
            ("http://a.example/", &["93.184.216.34"], "http scheme"),
            ("ftp://a.example/", &["93.184.216.34"], "ftp scheme"),
            ("https://user:pw@a.example/", &["93.184.216.34"], "userinfo with password"),
            ("https://user@a.example/", &["93.184.216.34"], "userinfo without password"),
            ("https://127.0.0.1/", &["93.184.216.34"], "IPv4 literal"),
            ("https://8.8.8.8/", &["93.184.216.34"], "public IPv4 literal still refused"),
            ("https://[2606:2800:220:1::1]/", &["93.184.216.34"], "IPv6 literal"),
            ("https://2130706433/", &["93.184.216.34"], "decimal IPv4 literal"),
            ("https://0x7f.1/", &["93.184.216.34"], "hex IPv4 literal"),
            ("https://localhost/", &["93.184.216.34"], "localhost"),
            ("https://LOCALHOST./", &["93.184.216.34"], "localhost with dot and case"),
            ("https://app.localhost/", &["93.184.216.34"], ".localhost"),
            ("https://printer.local/", &["93.184.216.34"], ".local"),
            ("https://db.corp.internal/", &["93.184.216.34"], ".internal"),
            ("not a url", &["93.184.216.34"], "garbage"),
            ("", &["93.184.216.34"], "empty"),
        ];
        for (url, answer, why) in cases {
            let r = validate_target(url, &ips(answer));
            assert!(r.is_err(), "{why}: {url} {answer:?} must be refused");
        }
        // resolver failure is an error, not a pass
        assert!(validate_target("https://a.example/", &|_: &str| Err::<Vec<IpAddr>, String>("nxdomain".into())).is_err());
        // public edge cases stay allowed
        for ok in ["100.63.255.255", "100.128.0.1", "172.15.0.1", "172.32.0.1", "169.253.1.1", "8.8.8.8", "2001:4860:4860::8888", "::ffff:8.8.8.8"] {
            assert!(validate_target("https://a.example/", &ips(&[ok])).is_ok(), "{ok} is public");
        }
    }

    #[test]
    fn audit_url_drops_query_fragment_and_userinfo() {
        assert_eq!(audit_url("https://user:pw@Example.com:8443/a/b?token=SECRET#frag"), "example.com:8443/a/b");
        assert_eq!(audit_url("https://example.com"), "example.com/");
    }

    #[test]
    fn html_to_text_strips_markup() {
        let h = "<html><head><title>T &amp; U</title><style>p{color:red}</style><script>var x='<p>no</p>';</script></head>\
                 <body><!-- hidden --><h1>Head</h1><p>One   two\n three</p><p>A &lt;b&gt; &#65; &#x42;</p><a href=\"x>y\">link</a><SCRIPT>bad()</SCRIPT>end</body></html>";
        let t = html_to_text(h);
        assert!(t.contains("T & U"), "{t}");
        assert!(t.contains("Head"));
        assert!(t.contains("One two three"));
        assert!(t.contains("A <b> A B"), "{t}");
        assert!(t.contains("link") && t.contains("end"));
        for gone in ["color:red", "var x", "no</p>", "hidden", "bad()", "<p>", "href"] {
            assert!(!t.contains(gone), "{gone} leaked: {t}");
        }
        assert!(!t.contains("\n\n\n"));
        assert_eq!(html_to_text("a < b"), "a < b");
        assert_eq!(html_to_text("<p>unterminated <b"), "unterminated");
    }

    // ---- F10: non-public address table
    #[test]
    fn f10_non_public_address_table() {
        let forbidden = [
            // IPv4
            "0.0.0.0", "0.1.2.3", "10.0.0.1", "100.64.0.1", "127.0.0.1", "169.254.169.254", "172.16.0.1", "192.0.0.1", "192.0.0.255", "192.0.2.1",
            "192.88.99.1", "192.168.0.1", "198.18.0.1", "198.19.255.254", "198.51.100.7", "203.0.113.9", "224.0.0.1", "239.255.255.255", "240.0.0.1",
            "255.255.255.255",
            // IPv6
            "::", "::1", "ff00::1", "ff02::1", "fc00::1", "fd00::1", "fe80::1", "febf::1", "fec0::1", "2001:db8::1", "2001:db8:ffff::1",
            "2001:0:1::1", "2002:7f00:1::1", "2002:a9fe:a9fe::1", "2002:808:808::1", "64:ff9b::a00:1", "64:ff9b::7f00:1", "64:ff9b::a9fe:a9fe",
            "64:ff9b:1::a00:1", "::ffff:127.0.0.1", "::ffff:10.0.0.1", "::ffff:192.0.2.1", "::ffff:198.18.0.1", "::7f00:1", "::a00:1", "::808:808",
        ];
        for ip in forbidden {
            assert!(is_forbidden_ip(ip.parse().unwrap()), "{ip} must be refused");
        }
        let public = [
            "8.8.8.8", "1.1.1.1", "93.184.216.34", "192.0.3.1", "192.1.0.1", "198.17.255.255", "198.20.0.1", "198.51.101.1", "203.0.114.1", "223.255.255.255",
            "2606:4700:4700::1111", "2001:4860:4860::8888", "2001:1::1", "2003::1", "64:ff9b::808:808", "::ffff:8.8.8.8", "64:ff9a::1",
        ];
        for ip in public {
            assert!(!is_forbidden_ip(ip.parse().unwrap()), "{ip} is public and must be allowed");
        }
    }

    // ---- F3: one normalised host for validation, pin and request URL
    #[test]
    fn f3_host_is_normalised_once_and_written_back() {
        let public = ips(&["93.184.216.34"]);
        for (raw, host) in [
            ("https://Example.COM/a", "example.com"),
            ("https://example.com./a", "example.com"),
            ("https://EXAMPLE.com./a?q=1", "example.com"),
            ("https://bücher.example./", "xn--bcher-kva.example"),
        ] {
            let t = validate_target(raw, &public).unwrap();
            assert_eq!(t.host, host, "{raw}");
            assert_eq!(t.url.host_str(), Some(host), "{raw}: the request URL carries exactly the pinned host");
        }
        // the resolver is asked for the same string that is pinned
        let asked = std::sync::Mutex::new(Vec::<String>::new());
        let r = |h: &str| {
            asked.lock().unwrap().push(h.to_string());
            Ok(vec!["93.184.216.34".parse::<IpAddr>().unwrap()])
        };
        let t = validate_target("https://Pin.Example./x", &r).unwrap();
        assert_eq!(asked.lock().unwrap().as_slice(), [t.host.clone()]);
        // hosts that would normalise to something else are refused
        for bad in ["https://example.com../", "https://exa..mple.com/", "https://localhost../", "https://app.local./"] {
            assert!(validate_target(bad, &public).is_err(), "{bad}");
        }
    }

    // ---- F8: hostile pages are converted in linear time
    #[test]
    fn f8_html_to_text_is_linear_on_hostile_input() {
        let limit = std::time::Duration::from_secs(2);
        let size = MAX_BODY_BYTES;
        let cases: Vec<(&str, String)> = vec![
            ("lone <", "<".repeat(size)),
            ("< followed by space", "< ".repeat(size / 2)),
            ("</ pairs", "</".repeat(size / 2)),
            ("<! pairs", "<!".repeat(size / 2)),
            ("<? pairs", "<?".repeat(size / 2)),
            ("<a quoted openers", "<a \"".repeat(size / 4)),
            ("<!-- openers", "<!--".repeat(size / 4)),
            ("<script openers", "<script>".repeat(size / 8)),
            ("ampersands", "&".repeat(size)),
            ("&#x", "&#x".repeat(size / 3)),
            ("a< b>", "a< b>".repeat(size / 5)),
        ];
        for (name, html) in cases {
            let start = std::time::Instant::now();
            let out = html_to_text(&html);
            let took = start.elapsed();
            assert!(took < limit, "{name}: {took:?}");
            assert!(out.len() <= MAX_TEXT_BYTES + 4, "{name}: output is capped");
        }
    }

    #[test]
    fn f8_output_is_capped() {
        let html = format!("<p>{}</p>", "word ".repeat(MAX_TEXT_BYTES));
        assert!(html_to_text(&html).len() <= MAX_TEXT_BYTES + 4);
    }

    #[test]
    fn f8_declarations_and_lone_brackets() {
        assert_eq!(html_to_text("<!DOCTYPE html><p>x</p>"), "x");
        assert_eq!(html_to_text("1 < 2 and 3 <4"), "1 < 2 and 3 <4");
        assert_eq!(html_to_text("a<?php echo 1; ?>b"), "ab");
    }
}
