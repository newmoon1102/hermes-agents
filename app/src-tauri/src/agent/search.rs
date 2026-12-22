//! `web_search` through the Brave Search API (contract T1: `brave_search`).
//!
//! The host is fixed in code (`BRAVE_BASE`); only tests pass another base through `AgentEnv::brave_base`.
//! The key travels only in the `X-Subscription-Token` header (marked sensitive) and never appears in output,
//! errors, audit entries or events. Redirects are refused, the request times out after 15 s, and the text
//! handed to the model is capped. Results are untrusted data.

use crate::error::{err, redact, CmdResult};
use crate::model::ErrorCode;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, ACCEPT};
use serde_json::Value;
use std::time::Duration;

/// Production base URL of the Brave Search API.
pub const BRAVE_BASE: &str = "https://api.search.brave.com";
const SEARCH_PATH: &str = "/res/v1/web/search";
pub const SEARCH_TIMEOUT: Duration = Duration::from_secs(15);
/// Output text handed to the model is cut to this many characters.
pub const MAX_OUTPUT_CHARS: usize = 20_000;
/// Longest response body that is parsed.
const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_QUERY_CHARS: usize = 300;
pub const DEFAULT_COUNT: u32 = 5;
pub const MAX_COUNT: u32 = 10;
/// Per result, title / url / snippet are cut to these lengths.
const MAX_TITLE: usize = 300;
const MAX_URL: usize = 1000;
const MAX_SNIPPET: usize = 1000;

fn clip(s: &str, max: usize) -> String {
    let one_line: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() <= max {
        one_line
    } else {
        one_line.chars().take(max).collect::<String>() + "…"
    }
}

/// Query as logged in the audit log: one line, at most 200 characters.
pub fn audit_query(q: &str) -> String {
    clip(q, 200)
}

/// Result of one search: the text for the model and how many results it holds.
#[derive(Debug, Clone)]
pub struct SearchOutput {
    pub text: String,
    pub count: usize,
}

/// Parse a Brave `web.results[]` response into the numbered plain-text list (`1. title\n   url\n   snippet`).
pub fn format_results(body: &Value, count: usize) -> SearchOutput {
    let results = body.pointer("/web/results").and_then(|r| r.as_array()).cloned().unwrap_or_default();
    let mut lines: Vec<String> = Vec::new();
    let mut n = 0usize;
    for r in results.iter().take(count) {
        let title = clip(r.get("title").and_then(|t| t.as_str()).unwrap_or(""), MAX_TITLE);
        let url = clip(r.get("url").and_then(|t| t.as_str()).unwrap_or(""), MAX_URL);
        if url.is_empty() {
            continue;
        }
        let snippet = clip(&strip_tags(r.get("description").and_then(|t| t.as_str()).unwrap_or("")), MAX_SNIPPET);
        n += 1;
        let mut item = format!("{n}. {}\n   {url}", if title.is_empty() { "(no title)" } else { &title });
        if !snippet.is_empty() {
            item.push_str(&format!("\n   {snippet}"));
        }
        lines.push(item);
    }
    if lines.is_empty() {
        return SearchOutput { text: "no results".to_string(), count: 0 };
    }
    let mut text = lines.join("\n");
    if text.chars().count() > MAX_OUTPUT_CHARS {
        text = text.chars().take(MAX_OUTPUT_CHARS).collect::<String>() + "\n...[truncated]";
    }
    SearchOutput { text, count: n }
}

/// Brave marks matches with `<strong>` in snippets; drop tags and decode the common entities.
fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#x27;", "'").replace("&#39;", "'")
}

/// GET `{base}/res/v1/web/search?q=..&count=..` with the subscription token. Errors are readable and
/// never contain the key.
pub async fn brave_search(base_url: &str, key: &str, query: &str, count: u32) -> CmdResult<SearchOutput> {
    let count = count.clamp(1, MAX_COUNT);
    let mut url = url::Url::parse(&format!("{}{SEARCH_PATH}", base_url.trim_end_matches('/'))).map_err(|_| err(ErrorCode::EConfig, "invalid search endpoint"))?;
    url.query_pairs_mut().append_pair("q", query).append_pair("count", &count.to_string());
    let mut headers = HeaderMap::new();
    let mut token = HeaderValue::from_str(key).map_err(|_| err(ErrorCode::EConfig, "Brave key contains characters not allowed in a header"))?;
    token.set_sensitive(true);
    headers.insert(HeaderName::from_static("x-subscription-token"), token);
    headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(SEARCH_TIMEOUT)
        .build()
        .map_err(|e| err(ErrorCode::EConfig, format!("cannot build HTTP client: {e}")))?;
    let mut resp = client.get(url).headers(headers).send().await.map_err(|e| {
        if e.is_timeout() {
            err(ErrorCode::ETimeout, "the search did not answer in time")
        } else {
            err(ErrorCode::EUnreachable, "cannot reach the Brave Search API").with_detail(redact(&e.to_string(), Some(key)))
        }
    })?;
    let status = resp.status().as_u16();
    match status {
        200..=299 => {}
        401 | 403 => return Err(err(ErrorCode::EAuth, "Brave key rejected")),
        429 => return Err(err(ErrorCode::EBusy, "Brave Search is rate limited; try again later")),
        s => return Err(err(ErrorCode::EHttp, format!("Brave Search returned HTTP {s}"))),
    }
    let too_large = || err(ErrorCode::ELimit, "the search response is too large");
    if resp.content_length().is_some_and(|n| n > MAX_BODY_BYTES as u64) {
        return Err(too_large());
    }
    // Read chunk by chunk and stop as soon as the cap is passed: memory never holds more than cap + one chunk.
    let mut bytes: Vec<u8> = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| err(ErrorCode::EProtocol, "the search response was cut off").with_detail(redact(&e.to_string(), Some(key))))? {
        if bytes.len() + chunk.len() > MAX_BODY_BYTES {
            return Err(too_large());
        }
        bytes.extend_from_slice(&chunk);
    }
    let body: Value = serde_json::from_slice(&bytes).map_err(|_| err(ErrorCode::EProtocol, "the search response is not valid JSON"))?;
    Ok(format_results(&body, count as usize))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn formats_numbered_list_and_strips_markup() {
        let body = json!({"web":{"results":[
            {"title":"A  title","url":"https://a.example/x","description":"snippet with <strong>bold</strong> &amp; more"},
            {"title":"","url":"https://b.example","description":""},
            {"title":"no url","description":"x"}
        ]}});
        let o = format_results(&body, 5);
        assert_eq!(o.count, 2);
        assert_eq!(o.text, "1. A title\n   https://a.example/x\n   snippet with bold & more\n2. (no title)\n   https://b.example");
    }

    #[test]
    fn empty_results_and_count_cap() {
        assert_eq!(format_results(&json!({}), 5).text, "no results");
        let many: Vec<Value> = (0..20).map(|i| json!({"title":format!("t{i}"),"url":format!("https://e/{i}"),"description":"d"})).collect();
        assert_eq!(format_results(&json!({"web":{"results":many}}), 3).count, 3);
    }

    #[test]
    fn output_is_capped() {
        let big = "x".repeat(900);
        let many: Vec<Value> = (0..10).map(|i| json!({"title":"t".repeat(300),"url":format!("https://e/{i}"),"description":big.clone()})).collect();
        let o = format_results(&json!({"web":{"results":many}}), 10);
        assert!(o.text.chars().count() <= MAX_OUTPUT_CHARS + 20);
    }

    #[test]
    fn audit_query_is_one_line_and_clipped() {
        let q = format!("a\nb {}", "z".repeat(500));
        let a = audit_query(&q);
        assert!(!a.contains('\n'));
        assert!(a.chars().count() <= 201);
    }
}
