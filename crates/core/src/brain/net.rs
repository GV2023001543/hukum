//! The only place that opens a network connection. Every request needs a
//! new permit from the gate, and Esc or a takeover ends it at once.

use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderName, HeaderValue, RETRY_AFTER};
use serde_json::Value;

use crate::keys::Key;
use crate::log;
use crate::privacy::Gate;
use crate::stop;
use crate::types::{Error, Result};

/// OpenRouter's list of models has almost a million.
const MAX_REPLY_BYTES: usize = 8_000_000;

pub struct Net {
    gate: Arc<Gate>,
    client: reqwest::Client,
    runtime: tokio::runtime::Runtime,
    /// How the user knows this service, for error messages.
    service: &'static str,
    unreachable: String,
    /// Esc ends a request of the task, but not the work behind it.
    background: bool,
}

/// The key as a header that never shows up in logs.
pub fn secret(key: &Key, before: &str) -> Result<HeaderValue> {
    let mut value = HeaderValue::from_str(&format!("{before}{}", key.expose()))
        .map_err(|_| Error::failed("the saved API key is damaged. Save it again."))?;
    value.set_sensitive(true);
    Ok(value)
}

pub fn bearer(key: &Key) -> Result<(HeaderName, HeaderValue)> {
    Ok((AUTHORIZATION, secret(key, "Bearer ")?))
}

pub struct Answer {
    pub status: u16,
    pub retry_after: Option<u64>,
    /// How many requests a minute are allowed, if the service says so.
    pub per_minute: Option<u32>,
    pub body: String,
}

impl Net {
    pub fn new(
        gate: Arc<Gate>,
        timeout: Duration,
        service: &'static str,
        unreachable: String,
    ) -> Result<Self> {
        let failed = || Error::failed("the network part of Hukum did not start. Restart Hukum.");
        let client = reqwest::Client::builder()
            // A redirect would skip the gate.
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(timeout)
            // Between requests nobody notices that the other side has closed the
            // connection. The local AI does that after 5 seconds.
            .pool_idle_timeout(Duration::from_secs(4))
            .build()
            .map_err(|_| failed())?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| failed())?;
        Ok(Self {
            gate,
            client,
            runtime,
            service,
            unreachable,
            background: false,
        })
    }

    /// For looking after the local AI, not for a task.
    pub fn in_background(gate: Arc<Gate>, timeout: Duration) -> Result<Self> {
        let net = Self::new(
            gate,
            timeout,
            "the local AI",
            "the local AI is not running.".into(),
        )?;
        Ok(Self {
            background: true,
            ..net
        })
    }

    /// May this address be used right now? Sends nothing.
    pub fn is_allowed(&self, address: &str) -> Result<()> {
        self.gate.permit(address).map(drop)
    }

    pub fn send(
        &self,
        address: &str,
        body: Option<&Value>,
        headers: &[(HeaderName, HeaderValue)],
        starts: &mut dyn FnMut(),
    ) -> Result<Answer> {
        if !self.background {
            stop::check()?;
        }
        let permit = self.gate.permit(address)?;
        let cloud = permit.is_cloud();
        starts();
        if !self.background {
            log::network(if cloud {
                "cloud request"
            } else {
                "local request"
            });
        }
        let url = permit.into_url();
        let mut request = match body {
            Some(body) => self
                .client
                .post(url)
                .header(CONTENT_TYPE, "application/json")
                .body(body.to_string()),
            None => self.client.get(url),
        };
        for (name, value) in headers {
            request = request.header(name, value);
        }

        // Never pass on the library's text: it can contain addresses.
        let failed = |error: reqwest::Error| {
            Error::failed(if error.is_timeout() {
                format!("{} did not answer in time. Try again.", self.service)
            } else {
                self.unreachable.clone()
            })
        };
        let work = async {
            let mut response = request.send().await.map_err(failed)?;
            let status = response.status().as_u16();
            let retry_after = response
                .headers()
                .get(RETRY_AFTER)
                .and_then(|v| v.to_str().ok()?.trim().parse().ok());
            let per_minute = response
                .headers()
                .get("x-ratelimit-limit")
                .and_then(|v| v.to_str().ok()?.trim().parse().ok());
            let mut bytes = Vec::new();
            while let Some(part) = response.chunk().await.map_err(failed)? {
                if bytes.len() + part.len() > MAX_REPLY_BYTES {
                    return Err(self.odd_answer());
                }
                bytes.extend_from_slice(&part);
            }
            Ok(Answer {
                status,
                retry_after,
                per_minute,
                body: String::from_utf8_lossy(&bytes).into_owned(),
            })
        };
        let stopped = async {
            loop {
                if !self.background
                    && let Err(error) = stop::check()
                {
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
        if self.background {
            return result;
        }
        log::network(match &result {
            Ok(answer) if answer.status == 200 => "answer",
            Ok(_) => "refused by the service",
            Err(Error::Stopped | Error::TakenOver) => "cancelled",
            Err(_) => "failed",
        });
        result
    }

    pub fn odd_answer(&self) -> Error {
        Error::failed(format!(
            "{} gave an answer I do not understand. Try again later.",
            self.service
        ))
    }
}

/// A tiny provider on this computer that gives fixed answers.
#[cfg(test)]
pub(crate) mod testing {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    pub struct Fake {
        /// For example `http://127.0.0.1:5000/`.
        pub address: String,
        pub requests: Arc<Mutex<Vec<String>>>,
    }

    fn is_complete(text: &str) -> bool {
        text.split_once("\r\n\r\n").is_some_and(|(head, body)| {
            let length = head
                .lines()
                .find_map(|l| {
                    let line = l.to_lowercase();
                    line.strip_prefix("content-length:")?.trim().parse().ok()
                })
                .unwrap_or(0);
            body.len() >= length
        })
    }

    pub fn fake<S: ToString>(answers: &[S]) -> Fake {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        let answers: Vec<String> = answers.iter().map(S::to_string).collect();
        std::thread::spawn(move || {
            for answer in answers {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut part = [0; 4096];
                loop {
                    let n = stream.read(&mut part).unwrap_or(0);
                    request.extend_from_slice(&part[..n]);
                    let text = String::from_utf8_lossy(&request).into_owned();
                    if n == 0 || is_complete(&text) {
                        seen.lock().unwrap().push(text);
                        break;
                    }
                }
                let _ = stream.write_all(answer.as_bytes());
            }
        });
        Fake { address, requests }
    }

    pub fn http(status: &str, headers: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\n{headers}Connection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::Duration;

    use super::*;

    /// llama-server closes a connection that was unused for 5 seconds. The
    /// next request must not go into that closed connection.
    #[test]
    fn a_request_after_a_pause_reaches_the_server() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut part = [0; 4096];
                while stream.read(&mut part).is_ok_and(|n| n > 0) {
                    stream
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                        .unwrap();
                }
            }
        });
        let gate = Arc::new(Gate::default());
        let net = Net::in_background(gate, Duration::from_secs(2)).unwrap();
        for pause in [0, 100, 5500] {
            std::thread::sleep(Duration::from_millis(pause));
            let answer = net.send(&address, None, &[], &mut || {});
            assert_eq!(answer.unwrap().body, "ok", "after {pause} ms");
        }
    }
}
