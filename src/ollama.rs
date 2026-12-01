use serde_json::{json, Value};
use std::time::Duration;

#[derive(Clone)]
pub struct Client {
    pub url: String,
    pub model: String,
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(3))
        .timeout(Duration::from_secs(900))
        .build()
}

impl Client {
    fn base(&self) -> String {
        self.url.trim_end_matches('/').to_string()
    }

    /// Lists installed models. Doubles as a "is Ollama running?" check.
    pub fn models(url: &str) -> Result<Vec<String>, String> {
        let v: Value = ureq::get(&format!("{}/api/tags", url.trim_end_matches('/')))
            .timeout(Duration::from_secs(4))
            .call()
            .map_err(|e| format!("Ollama not reachable at {url} ({e}). Start the Ollama app or run `ollama serve`."))?
            .into_json()
            .map_err(|e| e.to_string())?;
        Ok(v["models"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|m| m["name"].as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default())
    }

    pub fn chat(&self, system: &str, user: &str, json_mode: bool) -> Result<String, String> {
        let mut body = json!({
            "model": self.model,
            "stream": false,
            "messages": [{"role": "system", "content": system}, {"role": "user", "content": user}],
            "options": {"temperature": 0.3, "num_ctx": 8192}
        });
        if json_mode {
            body["format"] = json!("json");
        }
        let resp: Value = agent()
            .post(&format!("{}/api/chat", self.base()))
            .send_json(body)
            .map_err(|e| match e {
                ureq::Error::Status(404, _) => format!(
                    "Model '{}' not found. Run: ollama pull {}",
                    self.model, self.model
                ),
                other => other.to_string(),
            })?
            .into_json()
            .map_err(|e| e.to_string())?;
        resp["message"]["content"]
            .as_str()
            .map(String::from)
            .ok_or_else(|| "empty reply from model".to_string())
    }

    /// Ask for JSON; retry once if the model returns something unparseable.
    pub fn chat_json(&self, system: &str, user: &str) -> Result<Value, String> {
        let mut last = String::new();
        for _ in 0..2 {
            let raw = self.chat(system, user, true)?;
            match parse_loose(&raw) {
                Ok(v) => return Ok(v),
                Err(e) => last = e,
            }
        }
        Err(last)
    }
}

pub fn parse_loose(raw: &str) -> Result<Value, String> {
    match (raw.find('{'), raw.rfind('}')) {
        (Some(s), Some(e)) if e > s => {
            serde_json::from_str(&raw[s..=e]).map_err(|e| format!("bad JSON from model: {e}"))
        }
        _ => Err("no JSON in model reply".into()),
    }
}

// Lenient JSON accessors: small local models are sloppy about types.
pub fn jstr(v: &Value, k: &str) -> String {
    match v.get(k) {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Null) | None => String::new(),
        Some(o) => o.to_string(),
    }
}
pub fn jbool(v: &Value, k: &str) -> Option<bool> {
    match v.get(k)? {
        Value::Bool(b) => Some(*b),
        Value::String(s) => match s.trim().to_lowercase().as_str() {
            "true" | "yes" => Some(true),
            "false" | "no" => Some(false),
            _ => None,
        },
        _ => None,
    }
}
pub fn jarr(v: &Value, k: &str) -> Vec<Value> {
    v.get(k)
        .and_then(|a| a.as_array())
        .cloned()
        .unwrap_or_default()
}
pub fn jstrs(v: &Value, k: &str) -> Vec<String> {
    match v.get(k) {
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| {
                x.as_str()
                    .map(|s| s.trim().to_string())
                    .unwrap_or_else(|| x.to_string())
            })
            .filter(|s| !s.is_empty())
            .collect(),
        Some(Value::String(s)) if !s.trim().is_empty() => vec![s.trim().to_string()],
        _ => vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn loose_json() {
        let v = parse_loose("Sure! ```json\n{\"a\": 1, \"b\": [\"x\", 2]}\n``` hope that helps")
            .unwrap();
        assert_eq!(jstrs(&v, "b"), vec!["x", "2"]);
        assert!(parse_loose("no json").is_err());
    }
}
