use std::time::Duration;

use serde_json::Value;

use futures_util::StreamExt;

use crate::request::{build_stream_body, check_stop};
use crate::sse::{SseEvent, SseParser};
use crate::{Error, Request, build_body, parse_response};

pub const DEFAULT_BASE_URL: &str = "https://api.anthropic.com";
const API_VERSION: &str = "2026-10-21";
/// A whole answer at once: enough for a Correct batch of 8192 tokens on a
/// slower model.
const WHOLE_ANSWER: Duration = Duration::from_secs(240);
/// A streamed answer may run as long as it keeps sending.
const STREAM_SILENCE: Duration = Duration::from_secs(60);

/// Anthropic Messages API client. Cheap to clone: clones share their
/// connection pools, so keeping one client avoids a new TLS handshake per call.
#[derive(Clone)]
pub struct Client {
    /// For whole answers: limited by [`WHOLE_ANSWER`] only.
    http: reqwest::Client,
    /// For streamed answers: silence ends them.
    streaming: reqwest::Client,
    base_url: String,
    api_key: String,
}

impl Client {
    /// Connect timeout 10 s; the other limits are [`WHOLE_ANSWER`] and
    /// [`STREAM_SILENCE`].
    pub fn new(api_key: String, base_url: String) -> Result<Self, Error> {
        Self::with_silence(api_key, base_url, STREAM_SILENCE)
    }

    /// The silence limit cannot be on the client that waits for whole
    /// answers: reqwest counts the wait for the answer as silence too.
    fn with_silence(api_key: String, base_url: String, silence: Duration) -> Result<Self, Error> {
        // Redirects are not followed: reqwest would resend `x-api-key` (and
        // the text) to whatever host a redirect names, and the API never
        // redirects.
        let builder = || {
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(10))
        };
        let setup = |e: reqwest::Error| Error::Setup(e.to_string());
        Ok(Client {
            http: builder().build().map_err(setup)?,
            streaming: builder().read_timeout(silence).build().map_err(setup)?,
            base_url: base_url.trim_end_matches('/').to_string(),
            api_key,
        })
    }

    /// Key from `HUTARKA_API_KEY`; base URL from `HUTARKA_BASE_URL`, else the
    /// public API.
    pub fn from_env() -> Result<Self, Error> {
        let raw = std::env::var("HUTARKA_API_KEY").unwrap_or_default();
        let key = raw.trim().to_string();
        if key.is_empty() {
            return Err(Error::MissingKey);
        }
        let base = std::env::var("HUTARKA_BASE_URL")
            .ok()
            .filter(|b| !b.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_BASE_URL.to_string());
        Client::new(key, base)
    }

    /// Sends one request and returns the answer's text.
    pub async fn complete(&self, req: &Request) -> Result<String, Error> {
        let response = self
            .http
            .post(format!("{}/v1/messages", self.base_url))
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", API_VERSION)
            .json(&build_body(req))
            .timeout(WHOLE_ANSWER)
            .send()
            .await
            .map_err(network_error)?;
        let status = response.status();
        let body = response.text().await.map_err(network_error)?;
        if !status.is_success() {
            return Err(Error::Api {
                status: status.as_u16(),
                message: api_message(status, &body),
            });
        }
        let json: Value =
            serde_json::from_str(&body).map_err(|e| Error::BadResponse(e.to_string()))?;
        parse_response(&json)
    }

    /// Sends one streamed request: `on_text` gets each piece of text as it
    /// arrives; returns the whole text once the answer ends normally.
    pub async fn stream<F: FnMut(&str)>(
        &self,
        req: &Request,
        mut on_text: F,
    ) -> Result<String, Error> {
        let response = self
            .streaming
            .post(format!("{}/v1/messages", self.base_url))
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", API_VERSION)
            .json(&build_stream_body(req))
            .send()
            .await
            .map_err(network_error)?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.map_err(network_error)?;
            return Err(Error::Api {
                status: status.as_u16(),
                message: api_message(status, &body),
            });
        }
        let mut parser = SseParser::default();
        let mut text = String::new();
        let mut stop: Option<String> = None;
        let mut bytes = response.bytes_stream();
        // Ends at `message_stop`, without waiting for the server to close.
        'read: while let Some(chunk) = bytes.next().await {
            for event in parser.push(&chunk.map_err(network_error)?) {
                match event {
                    SseEvent::TextDelta(piece) => {
                        on_text(&piece);
                        text.push_str(&piece);
                    }
                    SseEvent::Stop(reason) => stop = reason.or(stop),
                    SseEvent::Error(message) => return Err(Error::Stream(message)),
                    SseEvent::MessageStop => break 'read,
                    SseEvent::Other => {}
                }
            }
        }
        check_stop(stop.as_deref())?;
        if text.is_empty() {
            return Err(Error::Empty);
        }
        Ok(text)
    }
}

/// A network error with its whole cause chain ("... : connection refused"),
/// since reqwest's own message leaves the cause out.
fn network_error(e: reqwest::Error) -> Error {
    let mut msg = if e.is_timeout() {
        "timed out".to_string()
    } else {
        e.to_string()
    };
    let mut source = std::error::Error::source(&e);
    while let Some(cause) = source {
        msg.push_str(": ");
        msg.push_str(&cause.to_string());
        source = cause.source();
    }
    Error::Network(msg)
}

/// One readable line for an API error: `error.message` from a JSON body;
/// otherwise the body collapsed to one line and capped at 200 characters;
/// the HTTP reason ("Bad Gateway") when the body is empty or HTML.
fn api_message(status: reqwest::StatusCode, body: &str) -> String {
    if let Some(message) = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.pointer("/error/message")?.as_str().map(str::to_string))
    {
        return message;
    }
    let line = body.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() || line.starts_with('<') {
        return status
            .canonical_reason()
            .unwrap_or("unknown error")
            .to_string();
    }
    line.chars().take(200).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};

    /// A model that thinks longer than a stream may be silent.
    #[tokio::test]
    async fn silence_ends_a_stream_but_not_the_wait_for_a_whole_answer() {
        let server = MockServer::start().await;
        let answer =
            json!({"content": [{"type": "text", "text": "ok"}], "stop_reason": "end_turn"});
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(answer)
                    .set_delay(Duration::from_millis(600)),
            )
            .mount(&server)
            .await;
        let client = Client::with_silence("k".into(), server.uri(), Duration::from_millis(150))
            .expect("client");
        let req = Request::new("m", "s", "t");
        assert_eq!(client.complete(&req).await.expect("answer"), "ok");
        let err = client.stream(&req, |_| {}).await.unwrap_err();
        assert!(err.to_string().contains("timed out"), "{err}");
    }
}
