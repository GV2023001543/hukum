//! What each AI service wants to be asked, and how it answers. An adapter
//! only writes and reads JSON. It never opens a connection: the gate, the
//! limits and the retries are the same for all of them, see remote.rs.

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use reqwest::header::{HeaderName, HeaderValue};
use serde_json::{Value, json};

use super::net;
use super::services::Id;
use crate::keys::Key;
use crate::types::Result;

/// One question for a model, the same for every service.
pub struct Ask<'a> {
    pub system: &'a str,
    /// Earlier questions with their answers, oldest first.
    pub before: &'a [(String, String)],
    pub text: &'a str,
    /// JPEG.
    pub picture: Option<&'a [u8]>,
    pub form: Form<'a>,
}

#[derive(Clone, Copy)]
pub enum Form<'a> {
    Words,
    /// JSON in exactly this format.
    Schema(&'a Value),
    /// A call of a function with these parameters.
    Function(&'a Value),
}

#[derive(Debug, PartialEq)]
pub enum Said {
    /// Empty if the answer was not usable.
    Text(String),
    /// The service does not want to do this.
    Refused,
}

pub type Header = (HeaderName, HeaderValue);

/// A kind of AI service.
pub trait AIProvider: Send {
    /// After the base address.
    fn chat(&self) -> &'static str;
    fn models(&self) -> &'static str;
    fn headers(&self, key: Option<&Key>) -> Result<Vec<Header>>;
    fn body(&self, model: &str, ask: &Ask) -> Value;
    fn read(&self, answer: &Value) -> Said;
    /// The names from the list of models.
    fn names(&self, list: &Value) -> Vec<String>;
    /// Something to ask first: does this model really run on this PC?
    fn where_it_runs(&self) -> Option<&'static str> {
        None
    }
}

pub fn adapter(id: Id) -> Box<dyn AIProvider> {
    match id {
        Id::Anthropic => Box::new(Anthropic),
        Id::Ollama => Box::new(Ollama),
        _ => Box::new(OpenAi { id }),
    }
}

const NAME: &str = "action";
const ABOUT: &str = "Do the one next action.";

fn names_in(list: &Value, field: &str) -> Vec<String> {
    let mut names: Vec<String> = list
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|model| model[field].as_str())
        .map(|name| name.strip_prefix("models/").unwrap_or(name).to_string())
        .collect();
    names.sort();
    names.dedup();
    names
}

/// OpenAI's Chat Completions. Most other services speak it too, each with
/// its own small differences.
struct OpenAi {
    id: Id,
}

impl OpenAi {
    /// Settings that not every service knows.
    fn tune(&self, model: &str, words: bool, body: &mut Value) {
        let low = |body: &mut Value| body["reasoning_effort"] = json!("low");
        match self.id {
            // What its docs recommend for agents, and tested with real tasks.
            Id::Holo => {
                body["max_tokens"] = json!(4096);
                body["temperature"] = json!(if words { 0.3 } else { 0.8 });
                if words {
                    // Thinking first took much longer, and people wait.
                    body["reasoning_effort"] = json!("none");
                }
            }
            Id::OpenAi => {
                body["max_completion_tokens"] = json!(8192);
                body["store"] = json!(false);
                if !["gpt-3", "gpt-4", "chatgpt"]
                    .iter()
                    .any(|old| model.starts_with(old))
                {
                    low(body);
                }
            }
            Id::Gemini => {
                body["max_tokens"] = json!(8192);
                if model.starts_with("gemini") {
                    low(body);
                }
            }
            Id::Groq => {
                // Free keys count this against their limit per minute.
                body["max_completion_tokens"] = json!(2048);
                if model.starts_with("qwen/") || model.starts_with("openai/gpt-oss") {
                    low(body);
                }
            }
            Id::OpenRouter => {
                body["max_tokens"] = json!(8192);
                body["provider"] = json!({"data_collection": "deny", "require_parameters": true});
            }
            _ => body["max_tokens"] = json!(4096),
        }
    }
}

impl AIProvider for OpenAi {
    fn chat(&self) -> &'static str {
        "chat/completions"
    }

    fn models(&self) -> &'static str {
        match self.id {
            Id::OpenRouter => "models?supported_parameters=structured_outputs",
            _ => "models",
        }
    }

    fn headers(&self, key: Option<&Key>) -> Result<Vec<Header>> {
        key.map(net::bearer).into_iter().collect()
    }

    fn body(&self, model: &str, ask: &Ask) -> Value {
        let mut messages = vec![json!({"role": "system", "content": ask.system})];
        for (question, answer) in ask.before {
            messages.push(json!({"role": "user", "content": question}));
            messages.push(json!({"role": "assistant", "content": answer}));
        }
        let content = match ask.picture {
            Some(jpeg) => {
                let url = format!("data:image/jpeg;base64,{}", BASE64.encode(jpeg));
                let mut picture = json!({"url": url});
                if self.id == Id::OpenAi {
                    picture["detail"] = json!("high");
                }
                json!([
                    {"type": "image_url", "image_url": picture},
                    {"type": "text", "text": ask.text},
                ])
            }
            None => json!(ask.text),
        };
        messages.push(json!({"role": "user", "content": content}));
        let mut body = json!({"model": model, "messages": messages});
        match ask.form {
            Form::Words => {}
            Form::Schema(schema) => {
                let mut format = json!({"name": NAME, "schema": schema});
                if self.id != Id::Holo {
                    format["strict"] = json!(true);
                }
                body["response_format"] = json!({"type": "json_schema", "json_schema": format});
            }
            Form::Function(schema) => {
                body["tools"] = json!([{
                    "type": "function",
                    "function": {"name": NAME, "description": ABOUT, "parameters": schema},
                }]);
                body["tool_choice"] = json!({"type": "function", "function": {"name": NAME}});
            }
        }
        self.tune(model, matches!(ask.form, Form::Words), &mut body);
        body
    }

    fn read(&self, answer: &Value) -> Said {
        let choice = &answer["choices"][0];
        let message = &choice["message"];
        let refused = message["refusal"]
            .as_str()
            .is_some_and(|why| !why.is_empty())
            || choice["finish_reason"] == "content_filter";
        if refused {
            return Said::Refused;
        }
        let call = &message["tool_calls"][0]["function"]["arguments"];
        let text = call.as_str().or(message["content"].as_str());
        Said::Text(text.unwrap_or_default().into())
    }

    fn names(&self, list: &Value) -> Vec<String> {
        names_in(&list["data"], "id")
    }
}

/// Claude's Messages API.
struct Anthropic;

impl AIProvider for Anthropic {
    fn chat(&self) -> &'static str {
        "messages"
    }

    fn models(&self) -> &'static str {
        "models?limit=1000"
    }

    fn headers(&self, key: Option<&Key>) -> Result<Vec<Header>> {
        let mut headers = vec![(
            HeaderName::from_static("anthropic-version"),
            HeaderValue::from_static("2026-10-21"),
        )];
        if let Some(key) = key {
            headers.push((HeaderName::from_static("x-api-key"), net::secret(key, "")?));
        }
        Ok(headers)
    }

    fn body(&self, model: &str, ask: &Ask) -> Value {
        let mut messages = Vec::new();
        for (question, answer) in ask.before {
            messages.push(json!({"role": "user", "content": question}));
            messages.push(json!({"role": "assistant", "content": answer}));
        }
        let mut content = Vec::new();
        if let Some(jpeg) = ask.picture {
            content.push(json!({"type": "image", "source": {
                "type": "base64", "media_type": "image/jpeg", "data": BASE64.encode(jpeg),
            }}));
        }
        content.push(json!({"type": "text", "text": ask.text}));
        messages.push(json!({"role": "user", "content": content}));
        // New models think as much as they need, and count that as well.
        let mut body = json!({
            "model": model,
            "max_tokens": 16000,
            "system": ask.system,
            "messages": messages,
        });
        match ask.form {
            Form::Words => {}
            Form::Schema(schema) => {
                body["output_config"] =
                    json!({"format": {"type": "json_schema", "schema": schema}});
            }
            Form::Function(schema) => {
                // New models do not accept that a function is forced.
                body["system"] = json!(format!(
                    "{}\nUse the function {NAME} to answer. Do not answer in words.",
                    ask.system
                ));
                body["tools"] =
                    json!([{"name": NAME, "description": ABOUT, "input_schema": schema}]);
            }
        }
        body
    }

    fn read(&self, answer: &Value) -> Said {
        match answer["stop_reason"].as_str() {
            Some("refusal") => return Said::Refused,
            // Its text and its calls must not be used.
            Some("schema_enforcement_failed") => return Said::Text(String::new()),
            _ => {}
        }
        let parts = answer["content"].as_array().map_or(&[][..], Vec::as_slice);
        if answer["stop_reason"] == "tool_use"
            && let Some(call) = parts.iter().find(|part| part["type"] == "tool_use")
        {
            return Said::Text(call["input"].to_string());
        }
        let text = parts.iter().rev().find_map(|part| part["text"].as_str());
        Said::Text(text.unwrap_or_default().into())
    }

    fn names(&self, list: &Value) -> Vec<String> {
        names_in(&list["data"], "id")
    }
}

/// Models that Ollama runs on this PC.
struct Ollama;

impl AIProvider for Ollama {
    fn chat(&self) -> &'static str {
        "api/chat"
    }

    fn models(&self) -> &'static str {
        "api/tags"
    }

    fn headers(&self, _: Option<&Key>) -> Result<Vec<Header>> {
        Ok(Vec::new())
    }

    fn body(&self, model: &str, ask: &Ask) -> Value {
        let mut messages = vec![json!({"role": "system", "content": ask.system})];
        for (question, answer) in ask.before {
            messages.push(json!({"role": "user", "content": question}));
            messages.push(json!({"role": "assistant", "content": answer}));
        }
        let mut last = json!({"role": "user", "content": ask.text});
        if let Some(jpeg) = ask.picture {
            last["images"] = json!([BASE64.encode(jpeg)]);
        }
        messages.push(last);
        let mut body = json!({
            "model": model,
            "messages": messages,
            "stream": false,
            // Small models think for minutes.
            "think": false,
            // Its usual size cuts off a window with many names.
            "options": {"num_ctx": 8192, "temperature": 0},
        });
        match ask.form {
            Form::Words => {}
            Form::Schema(schema) => body["format"] = schema.clone(),
            Form::Function(schema) => {
                body["tools"] = json!([{
                    "type": "function",
                    "function": {"name": NAME, "description": ABOUT, "parameters": schema},
                }]);
            }
        }
        body
    }

    fn read(&self, answer: &Value) -> Said {
        let message = &answer["message"];
        let call = &message["tool_calls"][0]["function"]["arguments"];
        Said::Text(match call {
            Value::Object(_) => call.to_string(),
            _ => message["content"].as_str().unwrap_or_default().into(),
        })
    }

    fn names(&self, list: &Value) -> Vec<String> {
        let models = list["models"].as_array().into_iter().flatten();
        let here: Vec<Value> = models.filter(|m| runs_here(m)).cloned().collect();
        names_in(&Value::Array(here), "name")
    }

    fn where_it_runs(&self) -> Option<&'static str> {
        Some("api/show")
    }
}

/// Ollama also offers models that run on its own servers.
pub fn runs_here(model: &Value) -> bool {
    ["remote_host", "remote_model"]
        .iter()
        .all(|field| model[*field].as_str().is_none_or(str::is_empty))
        && !model["name"]
            .as_str()
            .is_some_and(|name| name.ends_with("cloud"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask<'a>(form: Form<'a>, picture: Option<&'a [u8]>) -> Ask<'a> {
        Ask {
            system: "rules",
            before: &[],
            text: "question",
            picture,
            form,
        }
    }

    #[test]
    fn each_service_gets_its_own_format() {
        let schema = json!({"type": "object"});
        let body = |id, model: &str| {
            adapter(id).body(model, &ask(Form::Schema(&schema), Some(&[0xff, 0xd8])))
        };
        let picture = "data:image/jpeg;base64,/9g=";

        let openai = body(Id::OpenAi, "gpt-6.2-sol");
        assert_eq!(openai["response_format"]["json_schema"]["schema"], schema);
        assert_eq!(openai["response_format"]["json_schema"]["strict"], true);
        assert_eq!(
            openai["messages"][1]["content"][0]["image_url"]["url"],
            picture
        );
        assert_eq!(openai["store"], false);
        assert_eq!(openai["reasoning_effort"], "low");
        assert!(openai["max_tokens"].is_null() && openai["temperature"].is_null());
        assert!(body(Id::OpenAi, "gpt-4o")["reasoning_effort"].is_null());

        let holo = body(Id::Holo, "holo");
        assert!(holo["response_format"]["json_schema"]["strict"].is_null());
        assert!(holo["reasoning_effort"].is_null());

        assert!(body(Id::Groq, "llama-x")["reasoning_effort"].is_null());
        let router = body(Id::OpenRouter, "a/b");
        assert_eq!(router["provider"]["data_collection"], "deny");

        let claude = body(Id::Anthropic, "claude-opus-5-6");
        assert_eq!(claude["system"], "rules");
        assert_eq!(claude["output_config"]["format"]["schema"], schema);
        let source = &claude["messages"][0]["content"][0]["source"];
        assert_eq!(source["data"], "/9g=");
        // These end in an error with new models.
        for field in ["temperature", "thinking", "tool_choice"] {
            assert!(claude[field].is_null(), "{field}");
        }

        let ollama = body(Id::Ollama, "qwen");
        assert_eq!(ollama["format"], schema);
        assert_eq!(ollama["messages"][1]["images"][0], "/9g=");
        assert_eq!(ollama["stream"], false);
    }

    #[test]
    fn functions_can_carry_the_action() {
        let schema = json!({"type": "object"});
        for id in [Id::Gemini, Id::Groq, Id::Custom, Id::Ollama] {
            let body = adapter(id).body("m", &ask(Form::Function(&schema), None));
            assert_eq!(body["tools"][0]["function"]["parameters"], schema);
            assert!(body["response_format"].is_null());
        }
        let body = Anthropic.body("m", &ask(Form::Function(&schema), None));
        assert_eq!(body["tools"][0]["input_schema"], schema);

        let call = json!({"choices": [{"message": {"content": null, "tool_calls": [
            {"function": {"name": "action", "arguments": "{\"a\":1}"}}]}}]});
        assert_eq!(
            adapter(Id::Groq).read(&call),
            Said::Text("{\"a\":1}".into())
        );
        let call = json!({"message": {"content": "", "tool_calls": [
            {"function": {"name": "action", "arguments": {"a": 1}}}]}});
        assert_eq!(Ollama.read(&call), Said::Text("{\"a\":1}".into()));
        let call = json!({"stop_reason": "tool_use", "content": [
            {"type": "text", "text": "I will"}, {"type": "tool_use", "input": {"a": 1}}]});
        assert_eq!(Anthropic.read(&call), Said::Text("{\"a\":1}".into()));
    }

    #[test]
    fn answers_are_read_and_odd_ones_are_empty() {
        let claude = json!({"stop_reason": "end_turn", "content": [
            {"type": "thinking", "thinking": ""}, {"type": "text", "text": "hi"}]});
        assert_eq!(Anthropic.read(&claude), Said::Text("hi".into()));
        let broken = json!({"stop_reason": "schema_enforcement_failed",
            "content": [{"type": "text", "text": "{\"action\":"}]});
        assert_eq!(Anthropic.read(&broken), Said::Text(String::new()));
        assert_eq!(
            Anthropic.read(&json!({"stop_reason": "refusal", "content": []})),
            Said::Refused
        );
        let refused = json!({"choices": [{"message": {"content": null, "refusal": "no"}}]});
        assert_eq!(adapter(Id::OpenAi).read(&refused), Said::Refused);
        for id in super::super::services::ALL.iter().map(|about| about.id) {
            for odd in [
                json!(null),
                json!([]),
                json!({"choices": []}),
                json!({"content": 1}),
            ] {
                assert_eq!(adapter(id).read(&odd), Said::Text(String::new()));
            }
        }
    }

    #[test]
    fn the_key_goes_where_the_service_wants_it() {
        let key = Key::new("not-a-real-key").unwrap();
        let claude = Anthropic.headers(Some(&key)).unwrap();
        assert!(
            claude
                .iter()
                .any(|(name, value)| name == "x-api-key" && value.is_sensitive())
        );
        let openai = adapter(Id::Gemini).headers(Some(&key)).unwrap();
        assert_eq!(openai[0].0, "authorization");
        assert!(openai[0].1.is_sensitive());
        assert!(!format!("{claude:?}{openai:?}").contains("not-a-real-key"));
        assert!(Ollama.headers(Some(&key)).unwrap().is_empty());
    }

    #[test]
    fn models_in_the_cloud_are_not_listed_as_local() {
        let list = json!({"models": [
            {"name": "qwen:2b"},
            {"name": "big:cloud"},
            {"name": "huge", "remote_host": "https://ollama.com", "remote_model": "huge"},
        ]});
        assert_eq!(Ollama.names(&list), ["qwen:2b"]);
        let list = json!({"data": [{"id": "models/gemini-b"}, {"id": "gemini-a"}, {"x": 1}]});
        assert_eq!(adapter(Id::Gemini).names(&list), ["gemini-a", "gemini-b"]);
    }
}
