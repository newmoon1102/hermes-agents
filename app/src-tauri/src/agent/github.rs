//! The GitHub REST calls behind `git_publish`: who the token belongs to, and creating one new repository.
//! The host is fixed in code (`API_BASE`); only tests pass another base. The token travels only in the
//! `Authorization` header (marked sensitive) and never appears in output, errors or audit entries. Redirects are
//! refused, every request has a time limit, and nothing is ever deleted or changed on an existing repository.

use crate::error::{err, redact, CmdResult};
use crate::model::ErrorCode;
use reqwest::header::{HeaderMap, HeaderValue, ACCEPT, AUTHORIZATION, USER_AGENT};
use serde_json::{json, Value};
use std::time::Duration;

pub const API_BASE: &str = "https://api.github.com";
/// Where the repositories live (the address `git push` uses is `{GIT_BASE}/{owner}/{name}.git`).
pub const GIT_BASE: &str = "https://github.com";
const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_BODY: usize = 1024 * 1024;
pub const MAX_DESCRIPTION: usize = 350;

/// Repository names GitHub accepts, within what this app allows: 1..100 of letters, digits, `.`, `-`, `_`,
/// not starting with `.` or `-`, and not ending in `.git`.
pub fn check_repo_name(raw: &str) -> CmdResult<String> {
    let n = raw.trim();
    let ok = !n.is_empty()
        && n.len() <= 100
        && n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        && !n.starts_with(['.', '-'])
        && !n.to_ascii_lowercase().ends_with(".git")
        && n != "."
        && n != "..";
    if !ok {
        return Err(err(ErrorCode::EParse, "the repository name must be 1..100 letters, digits, '.', '-' or '_', not start with '.' or '-' and not end in .git"));
    }
    Ok(n.to_string())
}

pub fn check_description(raw: &str) -> CmdResult<String> {
    let d = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if d.chars().count() > MAX_DESCRIPTION {
        return Err(err(ErrorCode::EParse, format!("the description is longer than {MAX_DESCRIPTION} characters")));
    }
    Ok(d)
}

/// An account name as GitHub writes it; anything else is not trusted to go into an address.
fn check_login(v: &str) -> CmdResult<String> {
    let ok = !v.is_empty() && v.len() <= 39 && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') && !v.starts_with('-');
    if !ok {
        return Err(err(ErrorCode::EProtocol, "GitHub answered with an account name this app does not accept"));
    }
    Ok(v.to_string())
}

/// Standard base64 (the one `Authorization: Basic` needs).
pub(crate) fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

/// What git sends to github.com over https: `x-access-token` and the token, as Basic credentials.
pub fn basic_credentials(token: &str) -> String {
    base64(format!("x-access-token:{}", token.trim()).as_bytes())
}

fn client() -> CmdResult<reqwest::Client> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(TIMEOUT)
        .build()
        .map_err(|e| err(ErrorCode::EConfig, format!("cannot build HTTP client: {e}")))
}

fn headers(token: &str) -> CmdResult<HeaderMap> {
    let mut h = HeaderMap::new();
    let mut auth = HeaderValue::from_str(&format!("Bearer {}", token.trim())).map_err(|_| err(ErrorCode::EConfig, "the GitHub token contains characters not allowed in a header"))?;
    auth.set_sensitive(true);
    h.insert(AUTHORIZATION, auth);
    h.insert(ACCEPT, HeaderValue::from_static("application/vnd.github+json"));
    h.insert("x-github-api-version", HeaderValue::from_static("2022-11-28"));
    h.insert(USER_AGENT, HeaderValue::from_static("hermes-local-agent"));
    Ok(h)
}

async fn send(token: &str, req: reqwest::RequestBuilder) -> CmdResult<(u16, Value)> {
    let mut resp = req.headers(headers(token)?).send().await.map_err(|e| {
        if e.is_timeout() {
            err(ErrorCode::ETimeout, "GitHub did not answer in time")
        } else {
            err(ErrorCode::EUnreachable, "cannot reach the GitHub API").with_detail(redact(&e.to_string(), Some(token)))
        }
    })?;
    let status = resp.status().as_u16();
    let mut bytes: Vec<u8> = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|_| err(ErrorCode::EProtocol, "the GitHub answer was cut off"))? {
        if bytes.len() + chunk.len() > MAX_BODY {
            return Err(err(ErrorCode::ELimit, "the GitHub answer is too large"));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok((status, serde_json::from_slice(&bytes).unwrap_or(Value::Null)))
}

fn api_message(body: &Value) -> String {
    body.get("message").and_then(|m| m.as_str()).map(|m| m.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(200).collect()).unwrap_or_default()
}

/// The account the token belongs to (`GET /user`). Also proves the token works before anything is shown.
pub async fn current_login(base: &str, token: &str) -> CmdResult<String> {
    let (status, body) = send(token, client()?.get(format!("{}/user", base.trim_end_matches('/')))).await?;
    match status {
        200 => check_login(body.get("login").and_then(|l| l.as_str()).unwrap_or("")),
        401 | 403 => Err(err(ErrorCode::EAuth, "GitHub rejected the token (check it in Settings)")),
        429 => Err(err(ErrorCode::EBusy, "GitHub is rate limiting; try again later")),
        s => Err(err(ErrorCode::EHttp, format!("GitHub returned HTTP {s}"))),
    }
}

/// Create one empty repository for the token's account (`POST /user/repos`, no files, no README).
/// Returns the account name the repository belongs to.
pub async fn create_repo(base: &str, token: &str, name: &str, private: bool, description: &str) -> CmdResult<String> {
    let body = json!({"name": name, "private": private, "description": description, "auto_init": false, "has_wiki": false});
    let (status, answer) = send(token, client()?.post(format!("{}/user/repos", base.trim_end_matches('/'))).json(&body)).await?;
    match status {
        201 => check_login(answer.pointer("/owner/login").and_then(|l| l.as_str()).unwrap_or("")),
        401 => Err(err(ErrorCode::EAuth, "GitHub rejected the token (check it in Settings)")),
        403 => Err(err(ErrorCode::EAuth, "GitHub refused: the token may not create repositories (it needs the 'repo' scope or 'Administration: write')").with_detail(api_message(&answer))),
        422 => Err(err(ErrorCode::EInvalidState, "GitHub refused the repository: the name may already exist on your account").with_detail(api_message(&answer))),
        429 => Err(err(ErrorCode::EBusy, "GitHub is rate limiting; try again later")),
        s => Err(err(ErrorCode::EHttp, format!("GitHub returned HTTP {s}")).with_detail(api_message(&answer))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repository_names() {
        for ok in ["app", "my-app_2.0", "A", &"a".repeat(100)] {
            assert!(check_repo_name(ok).is_ok(), "{ok}");
        }
        for bad in ["", " ", ".hidden", "-x", "a b", "a/b", "x.git", "X.GIT", "..", "ü", "a\nb", &"a".repeat(101)] {
            assert!(check_repo_name(bad).is_err(), "{bad:?}");
        }
        assert_eq!(check_repo_name("  ok ").unwrap(), "ok");
    }

    #[test]
    fn base64_matches_the_standard_examples() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(basic_credentials("t"), "eC1hY2Nlc3MtdG9rZW46dA==");
    }

    #[test]
    fn descriptions_are_one_line_and_bounded() {
        assert_eq!(check_description("a\n b\t c").unwrap(), "a b c");
        assert!(check_description(&"x".repeat(351)).is_err());
    }

    #[test]
    fn only_plain_account_names_go_into_an_address() {
        assert!(check_login("octo-cat1").is_ok());
        for bad in ["", "-a", "a/b", "a b", "a..b", &"a".repeat(40), "a@b"] {
            assert!(check_login(bad).is_err(), "{bad:?}");
        }
    }
}
