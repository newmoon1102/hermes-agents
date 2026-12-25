//! A small MCP client (Model Context Protocol, "streamable HTTP" transport) for the GitHub MCP server.
//!
//! One short exchange per use: `initialize`, `notifications/initialized`, then `tools/list` or `tools/call`, then the
//! session is closed. The server is the one set in Settings (https; plain http only to this computer, for tests).
//! The token travels only in the `Authorization` header (marked sensitive) and never appears in output, errors,
//! audit entries or events. Redirects are refused, every request has a time limit, and every response is capped.
//! What the server sends back is untrusted data.
//!
//! Which tools may be called is decided here, not by the server: reads (`get_*`, `list_*`, `search_*`) always;
//! other tools only when Settings allow writes; anything that deletes, pushes, merges or forces never.

use crate::error::{err, redact, CmdResult};
use crate::model::ErrorCode;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use serde_json::{json, Value};
use std::time::Duration;

/// Production endpoint of the hosted GitHub MCP server.
pub const GITHUB_MCP_URL: &str = "https://api.githubcopilot.com/mcp/";
const PROTOCOL: &str = "2025-03-26";
const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;
/// Text handed to the model is cut to this many characters.
pub const MAX_OUTPUT_CHARS: usize = 20_000;
pub const MAX_ARGS_CHARS: usize = 20_000;
const MAX_TOOLS: usize = 200;

/// One tool of the server, as far as the model needs to know it.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolInfo {
    pub name: String,
    pub description: String,
    /// Names of the arguments and whether they are required, e.g. `owner*, repo*, page`.
    pub args: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CallOutput {
    pub text: String,
    pub is_error: bool,
}

/// Why a tool may not be called, or `None` when it may.
pub fn refuse_tool(name: &str, allow_writes: bool) -> Option<String> {
    if name.is_empty() || name.len() > 64 || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return Some("the tool name must be 1..64 letters, digits, '_' or '-'".to_string());
    }
    let lower = name.to_ascii_lowercase();
    if ["delete", "remove", "push", "merge", "force", "archive", "create_or_update", "upload"].iter().any(|w| lower.contains(w)) {
        return Some(format!("'{name}' deletes, pushes or merges, which this app never does through GitHub"));
    }
    let is_read = ["get_", "list_", "search_"].iter().any(|p| lower.starts_with(p));
    if !is_read && !allow_writes {
        return Some(format!("'{name}' changes something on GitHub; allow GitHub writes in Settings to use it"));
    }
    None
}

/// Endpoint check: https, a host, no credentials in the URL; http only to this computer.
pub fn check_url(raw: &str) -> CmdResult<url::Url> {
    let u = url::Url::parse(raw.trim()).map_err(|_| err(ErrorCode::EConfig, "the GitHub MCP address is not a valid URL"))?;
    let local = matches!(u.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
    let ok_scheme = u.scheme() == "https" || (u.scheme() == "http" && local);
    if !ok_scheme || u.host_str().is_none() || !u.username().is_empty() || u.password().is_some() || u.fragment().is_some() {
        return Err(err(ErrorCode::EConfig, "the GitHub MCP address must be an https:// URL without a user name or password"));
    }
    Ok(u)
}

pub fn audit_args(args: &Value) -> String {
    // Names only: the values are content (an issue text, a search) and stay out of the audit log.
    match args.as_object() {
        Some(o) if !o.is_empty() => {
            let mut k: Vec<&str> = o.keys().map(String::as_str).collect();
            k.sort_unstable();
            format!("args: {}", k.join(", "))
        }
        _ => "no args".to_string(),
    }
}

struct Session {
    http: reqwest::Client,
    url: url::Url,
    token: String,
    id: Option<String>,
    next: u64,
}

fn clip(s: &str, max: usize) -> String {
    let one: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= max { one } else { one.chars().take(max).collect::<String>() + "…" }
}

impl Session {
    fn headers(&self) -> CmdResult<HeaderMap> {
        let mut h = HeaderMap::new();
        let mut auth = HeaderValue::from_str(&format!("Bearer {}", self.token)).map_err(|_| err(ErrorCode::EConfig, "the GitHub token contains characters not allowed in a header"))?;
        auth.set_sensitive(true);
        h.insert(AUTHORIZATION, auth);
        h.insert(ACCEPT, HeaderValue::from_static("application/json, text/event-stream"));
        h.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        h.insert(HeaderName::from_static("mcp-protocol-version"), HeaderValue::from_static(PROTOCOL));
        if let Some(id) = &self.id {
            if let Ok(v) = HeaderValue::from_str(id) {
                h.insert(HeaderName::from_static("mcp-session-id"), v);
            }
        }
        Ok(h)
    }

    async fn open(raw_url: &str, token: &str) -> CmdResult<Session> {
        let url = check_url(raw_url)?;
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(TIMEOUT)
            .build()
            .map_err(|e| err(ErrorCode::EConfig, format!("cannot build HTTP client: {e}")))?;
        let mut s = Session { http, url, token: token.trim().to_string(), id: None, next: 1 };
        let init = json!({"protocolVersion": PROTOCOL, "capabilities": {}, "clientInfo": {"name": "hermes-local-agent", "version": env!("CARGO_PKG_VERSION")}});
        s.request("initialize", init).await?;
        s.notify("notifications/initialized").await?;
        Ok(s)
    }

    fn fail(&self, what: &str, e: reqwest::Error) -> crate::model::CommandError {
        if e.is_timeout() {
            err(ErrorCode::ETimeout, "GitHub did not answer in time")
        } else {
            err(ErrorCode::EUnreachable, format!("cannot reach the GitHub MCP server ({what})")).with_detail(redact(&e.to_string(), Some(&self.token)))
        }
    }

    async fn post(&mut self, body: Value) -> CmdResult<(reqwest::StatusCode, String, Vec<u8>)> {
        let mut resp = self.http.post(self.url.clone()).headers(self.headers()?).body(body.to_string()).send().await.map_err(|e| self.fail("request", e))?;
        if let Some(id) = resp.headers().get("mcp-session-id").and_then(|v| v.to_str().ok()) {
            self.id = Some(id.to_string());
        }
        let status = resp.status();
        let ctype = resp.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
        let too_large = || err(ErrorCode::ELimit, "the GitHub response is too large");
        if resp.content_length().is_some_and(|n| n > MAX_BODY_BYTES as u64) {
            return Err(too_large());
        }
        let mut bytes: Vec<u8> = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|e| self.fail("response", e))? {
            if bytes.len() + chunk.len() > MAX_BODY_BYTES {
                return Err(too_large());
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok((status, ctype, bytes))
    }

    async fn notify(&mut self, method: &str) -> CmdResult<()> {
        let (status, _, _) = self.post(json!({"jsonrpc": "2.0", "method": method})).await?;
        match status.as_u16() {
            200..=299 => Ok(()),
            s => Err(http_error(s)),
        }
    }

    async fn request(&mut self, method: &str, params: Value) -> CmdResult<Value> {
        let id = self.next;
        self.next += 1;
        let (status, ctype, bytes) = self.post(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})).await?;
        if !status.is_success() {
            return Err(http_error(status.as_u16()));
        }
        let text = String::from_utf8_lossy(&bytes);
        let msg = if ctype.starts_with("text/event-stream") { sse_reply(&text, id) } else { serde_json::from_str::<Value>(&text).ok() };
        let Some(msg) = msg else { return Err(err(ErrorCode::EProtocol, "the GitHub MCP server sent no usable answer")) };
        if let Some(e) = msg.get("error") {
            let m = e.get("message").and_then(|m| m.as_str()).unwrap_or("error");
            return Err(err(ErrorCode::EProtocol, format!("GitHub MCP error: {}", redact(&clip(m, 300), Some(&self.token)))));
        }
        msg.get("result").cloned().ok_or_else(|| err(ErrorCode::EProtocol, "the GitHub MCP answer has no result"))
    }

    /// Best effort: the session is over whatever the server answers.
    async fn close(self) {
        if let (Some(_), Ok(h)) = (&self.id, self.headers()) {
            let _ = self.http.delete(self.url.clone()).headers(h).send().await;
        }
    }
}

fn http_error(status: u16) -> crate::model::CommandError {
    match status {
        401 | 403 => err(ErrorCode::EAuth, "GitHub rejected the token (check it in Settings and that it may read what you asked for)"),
        429 => err(ErrorCode::EBusy, "GitHub is rate limiting; try again later"),
        s => err(ErrorCode::EHttp, format!("the GitHub MCP server returned HTTP {s}")),
    }
}

/// The JSON-RPC message with `id` inside a `text/event-stream` body (events are `data:` lines, blank-line separated).
fn sse_reply(body: &str, id: u64) -> Option<Value> {
    let mut data = String::new();
    let mut found = None;
    for line in body.lines().chain(std::iter::once("")) {
        if let Some(d) = line.strip_prefix("data:") {
            data.push_str(d.strip_prefix(' ').unwrap_or(d));
            data.push('\n');
        } else if line.is_empty() {
            if let Ok(v) = serde_json::from_str::<Value>(data.trim()) {
                if v.get("id").and_then(|i| i.as_u64()) == Some(id) {
                    found = Some(v);
                }
            }
            data.clear();
        }
    }
    found
}

fn arg_summary(schema: &Value) -> String {
    let required: Vec<&str> = schema.get("required").and_then(|r| r.as_array()).map(|a| a.iter().filter_map(|v| v.as_str()).collect()).unwrap_or_default();
    let Some(props) = schema.get("properties").and_then(|p| p.as_object()) else { return String::new() };
    let mut names: Vec<String> = props.keys().map(|k| format!("{k}{}", if required.contains(&k.as_str()) { "*" } else { "" })).collect();
    names.sort();
    clip(&names.join(", "), 200)
}

/// The tools the server offers (names, one-line descriptions, argument names).
pub async fn list_tools(url: &str, token: &str) -> CmdResult<Vec<ToolInfo>> {
    let mut s = Session::open(url, token).await?;
    let r = s.request("tools/list", json!({})).await;
    s.close().await;
    let r = r?;
    let mut out = Vec::new();
    for t in r.get("tools").and_then(|t| t.as_array()).into_iter().flatten().take(MAX_TOOLS) {
        let Some(name) = t.get("name").and_then(|n| n.as_str()) else { continue };
        out.push(ToolInfo {
            name: clip(name, 64),
            description: clip(t.get("description").and_then(|d| d.as_str()).unwrap_or(""), 200),
            args: arg_summary(t.get("inputSchema").unwrap_or(&Value::Null)),
        });
    }
    Ok(out)
}

/// Format the tool list as the model reads it; tools this app would refuse are left out.
pub fn format_tools(tools: &[ToolInfo], allow_writes: bool) -> String {
    let mut lines: Vec<String> = tools
        .iter()
        .filter(|t| refuse_tool(&t.name, allow_writes).is_none())
        .map(|t| format!("- {}({}): {}", t.name, t.args, t.description))
        .collect();
    if lines.is_empty() {
        return "no tools are available".to_string();
    }
    lines.insert(0, "GitHub tools (* = required argument):".to_string());
    let mut text = lines.join("\n");
    if text.chars().count() > MAX_OUTPUT_CHARS {
        text = text.chars().take(MAX_OUTPUT_CHARS).collect::<String>() + "\n...[truncated]";
    }
    text
}

/// Call one tool. The caller has already checked `refuse_tool`.
pub async fn call_tool(url: &str, token: &str, name: &str, arguments: &Value) -> CmdResult<CallOutput> {
    let mut s = Session::open(url, token).await?;
    let r = s.request("tools/call", json!({"name": name, "arguments": arguments})).await;
    let token = s.token.clone();
    s.close().await;
    let r = r?;
    let is_error = r.get("isError").and_then(|b| b.as_bool()).unwrap_or(false);
    let mut parts: Vec<String> = Vec::new();
    for c in r.get("content").and_then(|c| c.as_array()).into_iter().flatten() {
        match c.get("type").and_then(|t| t.as_str()) {
            Some("text") => parts.push(c.get("text").and_then(|t| t.as_str()).unwrap_or("").to_string()),
            Some("resource") => {
                if let Some(t) = c.pointer("/resource/text").and_then(|t| t.as_str()) {
                    parts.push(t.to_string());
                } else {
                    parts.push("[binary resource omitted]".to_string());
                }
            }
            _ => parts.push("[non-text content omitted]".to_string()),
        }
    }
    let mut text = redact(&parts.join("\n"), Some(&token));
    if text.trim().is_empty() {
        text = "(empty result)".to_string();
    }
    if text.chars().count() > MAX_OUTPUT_CHARS {
        text = text.chars().take(MAX_OUTPUT_CHARS).collect::<String>() + "\n...[truncated]";
    }
    Ok(CallOutput { text, is_error })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_are_allowed_writes_need_the_setting_and_destructive_names_never() {
        for n in ["get_issue", "list_pull_requests", "search_code"] {
            assert_eq!(refuse_tool(n, false), None, "{n}");
        }
        for n in ["create_issue", "add_issue_comment", "update_pull_request"] {
            assert!(refuse_tool(n, false).is_some(), "{n}");
            assert_eq!(refuse_tool(n, true), None, "{n}");
        }
        for n in ["delete_file", "push_files", "merge_pull_request", "force_x", "remove_label", "archive_repo", "Delete_File", "create_or_update_file", "upload_x"] {
            assert!(refuse_tool(n, true).is_some(), "{n}");
        }
        for n in ["", "a b", "../x", &"x".repeat(65), "get/issue"] {
            assert!(refuse_tool(n, true).is_some(), "{n:?}");
        }
    }

    #[test]
    fn only_https_or_this_computer_is_accepted() {
        assert!(check_url("https://api.githubcopilot.com/mcp/").is_ok());
        assert!(check_url("http://127.0.0.1:8080/mcp").is_ok());
        for bad in ["http://api.githubcopilot.com/mcp/", "ftp://x/y", "https://user:pw@x.example/", "not a url", "https://x.example/#f"] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn an_event_stream_answer_is_found_by_its_id() {
        let body = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/x\"}\n\nevent: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":7,\n data: \"result\":{\"a\":1}}\n\n";
        assert!(sse_reply(body, 7).is_none(), "a broken event is not an answer");
        let ok = "data: {\"jsonrpc\":\"2.0\",\"method\":\"n\"}\n\ndata: {\"jsonrpc\":\"2.0\",\"id\":3,\"result\":{\"a\":1}}\n";
        assert_eq!(sse_reply(ok, 3).unwrap()["result"]["a"], 1);
        assert!(sse_reply(ok, 4).is_none());
    }

    #[test]
    fn audit_keeps_argument_names_not_values() {
        assert_eq!(audit_args(&json!({"repo": "secret-repo", "owner": "me"})), "args: owner, repo");
        assert_eq!(audit_args(&json!({})), "no args");
    }
}
