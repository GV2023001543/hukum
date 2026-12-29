//! H Company's Holo. Checked against the official docs on 29 December 2026:
//! https://hub.hcompany.ai/models-api/chat-completions
//! Holo gives click places as 0 to 1000 of the picture, the same as Hukum.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue, RETRY_AFTER};
use serde_json::{Value, json};

use super::{Brain, SYSTEM_PROMPT, View, schema};
use crate::keys::Key;
use crate::log;
use crate::privacy::Gate;
use crate::prompt::Status;
use crate::stop;
use crate::types::{Error, Result};

const CLOUD: &str = "https://api.hcompany.ai/v1/";
const MODEL: &str = "holo3-1-35b-a3b";
const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_RETRIES: u32 = 3;
/// Longer waits are the user's decision.
const MAX_WAIT: Duration = Duration::from_secs(60);
const MAX_REPLY_BYTES: usize = 1_000_000;
const MAX_TOKENS: u32 = 4096;

/// Both are tested with real tasks (PRD section 12).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tuning {
    pub thinking: bool,
    pub temperature: f32,
}

impl Default for Tuning {
    /// What the docs recommend for agent loops.
    fn default() -> Self {
        Self {
            thinking: true,
            temperature: 0.8,
        }
    }
}

pub struct Holo {
    gate: Arc<Gate>,
    key: Key,
    base: String,
    client: reqwest::Client,
    runtime: tokio::runtime::Runtime,
    pub tuning: Tuning,
    /// The first wait after a "too many requests" without a time.
    pub first_wait: Duration,
}

struct Answer {
    status: u16,
    retry_after: Option<u64>,
    body: String,
}

impl Holo {
    pub fn new(gate: Arc<Gate>, key: Key) -> Result<Self> {
        Self::at(CLOUD, gate, key)
    }

    /// Another address, for tests. The gate still checks every request.
    pub fn at(base: &str, gate: Arc<Gate>, key: Key) -> Result<Self> {
        let failed = || Error::failed("the network part of Hukum did not start. Restart Hukum.");
        let client = reqwest::Client::builder()
            // A redirect would skip the gate.
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(TIMEOUT)
            .build()
            .map_err(|_| failed())?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| failed())?;
        Ok(Self {
            gate,
            key,
            base: base.into(),
            client,
            runtime,
            tuning: Tuning::default(),
            first_wait: Duration::from_secs(2),
        })
    }

    /// Ask which models this key may use. Nothing about the user is sent.
    pub fn test_key(&self, tell: &mut dyn FnMut(Status)) -> Result<()> {
        let body = self.request("models", None, tell)?;
        let value: Value = serde_json::from_str(&body).map_err(|_| odd_answer())?;
        let found = value["data"]
            .as_array()
            .is_some_and(|models| models.iter().any(|m| m["id"] == MODEL));
        if found {
            return Ok(());
        }
        Err(Error::failed(format!(
            "the key works, but it cannot use the model {MODEL}. Check your H Company account."
        )))
    }

    fn body(&self, view: &View) -> Value {
        let mut content = vec![json!({"type": "text", "text": view.to_text()})];
        if let Some(shot) = &view.shot {
            let url = format!("data:image/jpeg;base64,{}", BASE64.encode(&shot.jpeg));
            content.insert(0, json!({"type": "image_url", "image_url": {"url": url}}));
        }
        let mut body = json!({
            "model": MODEL,
            "messages": [
                {"role": "system", "content": SYSTEM_PROMPT},
                {"role": "user", "content": content},
            ],
            "response_format": {
                "type": "json_schema",
                "json_schema": {"name": "action", "schema": schema()},
            },
            "temperature": self.tuning.temperature,
            "max_tokens": MAX_TOKENS,
        });
        if !self.tuning.thinking {
            body["reasoning_effort"] = json!("none");
        }
        body
    }

    /// One request with its retries. Every try passes the gate again.
    fn request(
        &self,
        path: &str,
        body: Option<&Value>,
        tell: &mut dyn FnMut(Status),
    ) -> Result<String> {
        let address = format!("{}{path}", self.base);
        let mut wait = self.first_wait;
        for tries in 0..=MAX_RETRIES {
            let answer = self.send(&address, body, tell)?;
            let error = match answer.status {
                200 => return Ok(answer.body),
                429 => {
                    "the AI service says there were too many requests. Wait a minute and try \
                        again."
                }
                500..=599 => "the AI service has a problem right now. Try again later.",
                401 => {
                    return Err(Error::failed(
                        "the AI service did not accept the API key. Save it again: \
                         hukum-cli key set",
                    ));
                }
                402 | 403 => {
                    return Err(Error::failed(
                        "your H Company account cannot use this model. Check your account.",
                    ));
                }
                404 => {
                    return Err(Error::failed(format!(
                        "the AI service no longer has the model {MODEL}. Hukum needs an update."
                    )));
                }
                300..=399 => {
                    return Err(Error::refused(
                        "the AI service tried to send Hukum to another address.",
                    ));
                }
                _ => return Err(odd_answer()),
            };
            let pause = answer.retry_after.map_or(wait, Duration::from_secs);
            if tries == MAX_RETRIES || pause > MAX_WAIT {
                return Err(Error::failed(error));
            }
            wait *= 2;
            log::network("waiting");
            tell(Status::Waiting(pause));
            stop::sleep(pause)?;
        }
        Err(odd_answer())
    }

    /// Esc and takeover end the request at once.
    fn send(
        &self,
        address: &str,
        body: Option<&Value>,
        tell: &mut dyn FnMut(Status),
    ) -> Result<Answer> {
        stop::check()?;
        let permit = self.gate.permit(address)?;
        if permit.is_cloud() {
            tell(Status::Sending);
        }
        log::network("request");
        let mut key = HeaderValue::from_str(&format!("Bearer {}", self.key.expose()))
            .map_err(|_| Error::failed("the saved API key is damaged. Save it again."))?;
        key.set_sensitive(true);
        let url = permit.into_url();
        let request = match body {
            Some(body) => self
                .client
                .post(url)
                .header(CONTENT_TYPE, "application/json")
                .body(body.to_string()),
            None => self.client.get(url),
        }
        .header(AUTHORIZATION, key);

        let work = async {
            let mut response = request.send().await.map_err(network_error)?;
            let status = response.status().as_u16();
            let retry_after = response
                .headers()
                .get(RETRY_AFTER)
                .and_then(|v| v.to_str().ok()?.trim().parse().ok());
            let mut bytes = Vec::new();
            while let Some(part) = response.chunk().await.map_err(network_error)? {
                if bytes.len() + part.len() > MAX_REPLY_BYTES {
                    return Err(odd_answer());
                }
                bytes.extend_from_slice(&part);
            }
            Ok(Answer {
                status,
                retry_after,
                body: String::from_utf8_lossy(&bytes).into_owned(),
            })
        };
        let stopped = async {
            loop {
                if let Err(error) = stop::check() {
                    return error;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let result = self.runtime.block_on(async {
            tokio::select! {
                answer = work => answer,
                error = stopped => Err(error),
            }
        });
        log::network(match &result {
            Ok(answer) if answer.status == 200 => "answer",
            Ok(_) => "refused by the service",
            Err(Error::Stopped | Error::TakenOver) => "cancelled",
            Err(_) => "failed",
        });
        result
    }
}

impl Brain for Holo {
    fn ready(&self) -> Result<()> {
        self.gate.permit(&self.base).map(drop)
    }

    fn next(&mut self, view: &View, tell: &mut dyn FnMut(Status)) -> Result<String> {
        let answer = self.request("chat/completions", Some(&self.body(view)), tell)?;
        // A strange answer becomes an empty reply, which is asked once more.
        let value: Value = serde_json::from_str(&answer).unwrap_or_default();
        let reply = &value["choices"][0]["message"]["content"];
        Ok(reply.as_str().unwrap_or_default().to_string())
    }
}

fn odd_answer() -> Error {
    Error::failed("the AI service gave an answer I do not understand. Try again later.")
}

/// Never pass on the library's text: it can contain addresses.
fn network_error(error: reqwest::Error) -> Error {
    Error::failed(if error.is_timeout() {
        "the AI service did not answer within 30 seconds. Try again."
    } else {
        "I could not reach the AI service. Check your internet connection and try again."
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Mutex;
    use std::time::Instant;

    const KEY: &str = "not-a-real-key";

    /// A tiny provider on this computer that gives fixed answers.
    struct Fake {
        address: String,
        requests: Arc<Mutex<Vec<String>>>,
    }

    fn fake(answers: &[&str]) -> Fake {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/v1/", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        let answers: Vec<String> = answers.iter().map(|a| a.to_string()).collect();
        std::thread::spawn(move || {
            for answer in answers {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut part = [0; 4096];
                loop {
                    let n = stream.read(&mut part).unwrap_or(0);
                    request.extend_from_slice(&part[..n]);
                    let text = String::from_utf8_lossy(&request).into_owned();
                    let done = text.split_once("\r\n\r\n").is_some_and(|(head, body)| {
                        let length = head
                            .lines()
                            .find_map(|l| {
                                l.to_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|n| n.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        body.len() >= length
                    });
                    if done || n == 0 {
                        seen.lock().unwrap().push(text);
                        break;
                    }
                }
                if answer == "silence" {
                    std::thread::sleep(Duration::from_secs(5));
                }
                let _ = stream.write_all(answer.as_bytes());
            }
        });
        Fake { address, requests }
    }

    fn http(status: &str, headers: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\n{headers}Connection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
    }

    fn good(content: &str) -> String {
        let body = json!({"choices": [{"message": {"content": content}}]});
        http("200 OK", "", &body.to_string())
    }

    fn holo(fake: &Fake) -> Holo {
        let gate = Arc::new(Gate::default());
        let mut holo = Holo::at(&fake.address, gate, Key::new(KEY).unwrap()).unwrap();
        holo.first_wait = Duration::from_millis(20);
        holo
    }

    fn ask(holo: &mut Holo) -> (Result<String>, usize) {
        let mut waits = 0;
        let result = holo.next(&View::default(), &mut |status| {
            waits += usize::from(matches!(status, Status::Waiting(_)));
        });
        (result, waits)
    }

    #[test]
    fn a_good_answer_comes_through() {
        let fake = fake(&[&good("{\"action\":\"wait\"}")]);
        let (reply, _) = ask(&mut holo(&fake));
        assert_eq!(reply.unwrap(), "{\"action\":\"wait\"}");
        let requests = fake.requests.lock().unwrap();
        assert!(requests[0].starts_with("POST /v1/chat/completions "));
        assert!(requests[0].contains(MODEL) && requests[0].contains("json_schema"));
    }

    #[test]
    fn too_many_requests_waits_then_retries() {
        let busy = http("429 Too Many Requests", "", "{}");
        let fake = fake(&[&busy, &busy, &good("ok")]);
        let (reply, waits) = ask(&mut holo(&fake));
        assert_eq!((reply.unwrap().as_str(), waits), ("ok", 2));
    }

    #[test]
    fn the_time_from_the_service_is_used() {
        let busy = http("429 Too Many Requests", "Retry-After: 1\r\n", "{}");
        let fake = fake(&[&busy, &good("ok")]);
        let start = Instant::now();
        assert!(ask(&mut holo(&fake)).0.is_ok());
        assert!(start.elapsed() >= Duration::from_secs(1));
    }

    #[test]
    fn it_gives_up_after_three_retries() {
        let busy = http("429 Too Many Requests", "", "{}");
        let fake = fake(&[&busy; 6].map(|b| b.as_str()));
        let (reply, waits) = ask(&mut holo(&fake));
        assert!(matches!(reply, Err(Error::Failed(_))));
        assert_eq!((waits, fake.requests.lock().unwrap().len()), (3, 4));
    }

    #[test]
    fn a_very_long_wait_is_not_started() {
        let busy = http("429 Too Many Requests", "Retry-After: 99999\r\n", "{}");
        let fake = fake(&[&busy]);
        let start = Instant::now();
        assert!(ask(&mut holo(&fake)).0.is_err());
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn strange_answers_never_crash() {
        for answer in [
            http("200 OK", "", ""),
            http("200 OK", "", "<html>"),
            http("200 OK", "", "{\"choices\":[]}"),
            http(
                "200 OK",
                "",
                "{\"choices\":[{\"message\":{\"content\":null}}]}",
            ),
        ] {
            assert_eq!(ask(&mut holo(&fake(&[&answer]))).0.unwrap(), "");
        }
        for answer in [
            "garbage".to_string(),
            String::new(),
            http("401 Unauthorized", "", "no"),
            http("404 Not Found", "", "{}"),
            http("418 Teapot", "", "{}"),
        ] {
            let error = ask(&mut holo(&fake(&[&answer]))).0.unwrap_err();
            assert!(matches!(error, Error::Failed(_)));
            assert!(!error.to_string().contains(KEY));
        }
    }

    #[test]
    fn a_redirect_is_never_followed() {
        let target = fake(&[&good("stolen")]);
        let header = format!("Location: {}\r\n", target.address);
        let fake = fake(&[&http("307 Temporary Redirect", &header, "")]);
        assert!(matches!(ask(&mut holo(&fake)).0, Err(Error::Refused(_))));
        assert!(target.requests.lock().unwrap().is_empty());
    }

    #[test]
    fn no_internet_is_a_clear_error() {
        let free = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/v1/", free.local_addr().unwrap());
        drop(free);
        let gate = Arc::new(Gate::default());
        let mut holo = Holo::at(&address, gate, Key::new(KEY).unwrap()).unwrap();
        let error = ask(&mut holo).0.unwrap_err().to_string();
        assert!(error.contains("internet"), "{error}");
    }

    #[test]
    fn private_mode_sends_nothing() {
        let gate = Arc::new(Gate::default());
        gate.set_cloud_consent(true);
        let mut holo = Holo::new(gate, Key::new(KEY).unwrap()).unwrap();
        let mut told = 0;
        assert!(matches!(holo.ready(), Err(Error::Refused(_))));
        let result = holo.next(&View::default(), &mut |_| told += 1);
        assert!(matches!(result, Err(Error::Refused(_))));
        assert!(matches!(
            holo.test_key(&mut |_| told += 1),
            Err(Error::Refused(_))
        ));
        assert_eq!(told, 0);
    }

    #[test]
    fn the_picture_and_the_settings_are_sent() {
        let mut holo = holo(&Fake {
            address: "http://127.0.0.1:9/v1/".into(),
            requests: Arc::default(),
        });
        let view = View {
            shot: Some(crate::capture::testing::shot(Default::default())),
            ..View::default()
        };
        let body = holo.body(&view);
        let url = &body["messages"][1]["content"][0]["image_url"]["url"];
        assert_eq!(url, "data:image/jpeg;base64,/9g=");
        assert!(body["reasoning_effort"].is_null());
        holo.tuning.thinking = false;
        assert_eq!(holo.body(&view)["reasoning_effort"], "none");
    }
}
