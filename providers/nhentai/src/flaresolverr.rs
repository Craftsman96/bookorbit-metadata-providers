//! An optional FlareSolverr (https://github.com/FlareSolverr/FlareSolverr) instance, which loads a
//! page in a real browser and hands back what the browser got.

use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::nhentai::{describe, UpstreamError};

/// How long FlareSolverr may take over one page.
const MAX_TIMEOUT: Duration = Duration::from_secs(20);

pub struct FlareSolverr {
    endpoint: String,
    http: reqwest::Client,
}

/// nhentai's answer as the browser saw it.
pub struct Solved {
    pub status: u16,
    pub retry_after: u64,
    pub body: Vec<u8>,
}

#[derive(Deserialize)]
struct Reply {
    #[serde(default)]
    status: String,
    #[serde(default)]
    message: String,
    solution: Option<Solution>,
}

#[derive(Deserialize)]
struct Solution {
    #[serde(default)]
    status: u16,
    #[serde(default)]
    headers: Map<String, Value>,
    #[serde(default)]
    response: String,
}

impl FlareSolverr {
    /// `url` is FlareSolverr's address, such as `http://flaresolverr:8191`; `/v1` may be left off.
    pub fn new(url: &str) -> Self {
        let base = url.trim().trim_end_matches('/');
        let endpoint = if base.ends_with("/v1") {
            base.to_string()
        } else {
            format!("{base}/v1")
        };
        let http = reqwest::Client::builder()
            .timeout(MAX_TIMEOUT + Duration::from_secs(5))
            .build()
            .expect("could not build the HTTP client");
        Self { endpoint, http }
    }

    pub async fn get(&self, url: &str) -> Result<Solved, UpstreamError> {
        let failed = |error: reqwest::Error| {
            UpstreamError::Failed(format!("FlareSolverr failed: {}", describe(&error)))
        };
        let res = self
            .http
            .post(&self.endpoint)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(
                json!({
                    "cmd": "request.get",
                    "url": url,
                    "maxTimeout": MAX_TIMEOUT.as_millis() as u64,
                })
                .to_string(),
            )
            .send()
            .await
            .map_err(failed)?;
        let body = res.bytes().await.map_err(failed)?;
        let reply: Reply = serde_json::from_slice(&body).map_err(|error| {
            UpstreamError::Failed(format!("FlareSolverr answer unreadable: {error}"))
        })?;
        let solution = match (reply.status.as_str(), reply.solution) {
            ("ok", Some(solution)) => solution,
            _ => {
                return Err(UpstreamError::Failed(format!(
                    "FlareSolverr could not load the page: {}",
                    reply.message
                )))
            }
        };
        let retry_after = solution
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("retry-after"))
            .and_then(|(_, value)| value.as_str())
            .and_then(|value| value.trim().parse::<u64>().ok())
            .filter(|seconds| *seconds > 0)
            .unwrap_or(60);
        Ok(Solved {
            status: solution.status,
            retry_after,
            body: json_in_page(&solution.response).into_bytes(),
        })
    }
}

/// A browser shows a JSON answer as a page with the JSON in a `<pre>`; this takes it back out.
pub fn json_in_page(page: &str) -> String {
    let trimmed = page.trim();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        return trimmed.to_string();
    }
    let Some(open) = trimmed.find("<pre") else {
        return trimmed.to_string();
    };
    let Some(start) = trimmed[open..].find('>').map(|at| open + at + 1) else {
        return trimmed.to_string();
    };
    let end = trimmed[start..]
        .find("</pre>")
        .map_or(trimmed.len(), |at| start + at);
    unescape(&trimmed[start..end])
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_comes_out_of_the_browser_page() {
        let page = r#"<html><head><meta name="color-scheme" content="light dark"></head><body><pre style="word-wrap: break-word; white-space: pre-wrap;">{"title":"A &amp; B &lt;3"}</pre><div class="json-formatter-container"></div></body></html>"#;
        assert_eq!(json_in_page(page), r#"{"title":"A & B <3"}"#);
        assert_eq!(json_in_page(" {\"a\":1} "), "{\"a\":1}");
        assert_eq!(json_in_page("[]"), "[]");
    }

    #[test]
    fn endpoint_gets_v1_once() {
        assert_eq!(
            FlareSolverr::new("http://fs:8191/").endpoint,
            "http://fs:8191/v1"
        );
        assert_eq!(
            FlareSolverr::new("http://fs:8191/v1").endpoint,
            "http://fs:8191/v1"
        );
    }
}
