use crate::ollama::ChatMessage;
use serde_json::json;

/// The model used when none is chosen.
///
/// Sonnet rather than Haiku for Anthropic: the job here is writing a typed
/// strategy policy from a sentence, which is reasoning, and the cheaper model
/// produces schemas that validate and rules that do not mean what was asked.
/// The saving is a fraction of a cent against a policy that trades money.
pub fn default_model(provider: &str) -> &'static str {
    match provider {
        "openai" => "gpt-4o-mini",
        "anthropic" => "claude-sonnet-5",
        "gemini" => "gemini-1.5-flash",
        // Only a fallback. `free_openrouter_model` asks which models are
        // actually free before this is reached, because a slug written down
        // here is one that stops existing without anybody noticing.
        "openrouter" => "",
        _ => "",
    }
}

/// Models worth offering, per provider, cheapest first.
pub fn models(provider: &str) -> &'static [(&'static str, &'static str)] {
    match provider {
        "openai" => &[
            ("gpt-4o-mini", "Fast and cheap. Fine for orders and summaries."),
            ("gpt-4o", "Better at turning a sentence into rules."),
        ],
        "anthropic" => &[
            ("claude-haiku-4-5-20251001", "Fast and cheap."),
            ("claude-sonnet-5", "Best balance for writing strategies."),
            ("claude-opus-5", "Strongest reasoning, slowest and dearest."),
        ],
        "gemini" => &[
            ("gemini-1.5-flash", "Fast and cheap."),
            ("gemini-1.5-pro", "Stronger reasoning."),
        ],
        // Free first. The paid ones are better at writing a strategy, but they
        // need credit on the account, and it is worth being able to see which
        // is which before picking.
        "openrouter" => &[
            ("deepseek/deepseek-chat-v3.1:free", "Free — no credit needed."),
            ("meta-llama/llama-3.3-70b-instruct:free", "Free — larger, sometimes slower."),
            ("anthropic/claude-sonnet-4.5", "Claude Sonnet — needs credit. Best at strategies."),
            ("openai/gpt-4o-mini", "GPT-4o mini — needs credit, cheap."),
            ("openai/gpt-4o", "GPT-4o — needs credit."),
        ],
        _ => &[],
    }
}

/// Does this key actually work?
///
/// One cheap call before anything is stored. Without it a mistyped key is
/// saved, reported as "Connected", and fails at the moment someone is trying
/// to place a trade — the worst time to discover it. The reply is discarded;
/// only whether the provider accepted the credential matters.
pub async fn verify(provider: &str, api_key: &str, model: &str) -> Result<String, String> {
    if api_key.trim().is_empty() {
        return Err("No key given.".into());
    }
    let model = if model.is_empty() { default_model(provider) } else { model };
    let probe = [ChatMessage { role: "user".into(), content: "Reply with the single word: ok".into() }];
    // The probe asks for one word. Left uncapped it was budgeted at the
    // model's ceiling and refused for want of credit to cover a reply that
    // was never going to be written.

    match chat(provider, api_key, model, &probe).await {
        Ok(_) => Ok(format!("{} connected — {model} answered.", label(provider))),
        Err(e) => {
            // The provider's own words, which say whether it is the key, the
            // model name, or the billing that is wrong. Replacing that with
            // "connection failed" throws away the only useful part.
            Err(format!("{} refused the key: {e}", label(provider)))
        }
    }
}

/// A model OpenRouter is giving away right now.
///
/// The default used to be a slug written down once — and slugs move. Ours went
/// away, and the app reported "OpenRouter refused the key" for a key that was
/// perfectly good: the account was fine, the model was not there any more.
/// Naming a different one would only move the expiry date.
///
/// So the list is asked for. Anything ending `:free` costs nothing, and the
/// widest context among them is a reasonable pick when we know nothing else
/// about what someone will ask.
pub async fn free_openrouter_model(api_key: &str) -> Option<String> {
    let client = reqwest::Client::new();
    let v: serde_json::Value = client
        .get("https://openrouter.ai/api/v1/models")
        .bearer_auth(api_key)
        .send()
        .await
        .ok()?
        .json()
        .await
        .ok()?;

    let mut best: Option<(u64, String)> = None;
    for m in v["data"].as_array()? {
        let id = m["id"].as_str()?;
        if !id.ends_with(":free") {
            continue;
        }
        let ctx = m["context_length"].as_u64().unwrap_or(0);
        if best.as_ref().is_none_or(|(c, _)| ctx > *c) {
            best = Some((ctx, id.to_string()));
        }
    }
    best.map(|(_, id)| id)
}

pub fn label(provider: &str) -> &'static str {
    match provider {
        "openai" => "ChatGPT",
        "anthropic" => "Claude",
        "gemini" => "Gemini",
        "openrouter" => "OpenRouter",
        _ => "Cloud",
    }
}

/// Chat with a cloud provider using a full message list (system + history).
pub async fn chat(
    provider: &str,
    api_key: &str,
    model: &str,
    messages: &[ChatMessage],
) -> Result<String, String> {
    let client = reqwest::Client::new();
    let model = if model.is_empty() { default_model(provider) } else { model };

    match provider {
        "openai" | "openrouter" => {
            let resp = client
                .post(if provider == "openrouter" {
                    "https://openrouter.ai/api/v1/chat/completions"
                } else {
                    "https://api.openai.com/v1/chat/completions"
                })
                .bearer_auth(api_key)
                .json(&json!({ "model": model, "messages": messages, "max_tokens": 2048 }))
                .send()
                .await
                .map_err(|e| format!("Couldn't reach {}: {}", label(provider), e.without_url()))?;
            let v: serde_json::Value =
                resp.json().await.map_err(|e| e.without_url().to_string())?;
            if let Some(err) = v["error"]["message"].as_str() {
                return Err(format!("{}: {err}", label(provider)));
            }
            Ok(v["choices"][0]["message"]["content"].as_str().unwrap_or("").to_string())
        }
        "anthropic" => {
            // Anthropic takes system separately from the message list.
            let system = messages
                .iter()
                .find(|m| m.role == "system")
                .map(|m| m.content.clone())
                .unwrap_or_default();
            let msgs: Vec<_> = messages
                .iter()
                .filter(|m| m.role != "system")
                .map(|m| json!({ "role": m.role, "content": m.content }))
                .collect();
            let resp = client
                .post("https://api.anthropic.com/v1/messages")
                .header("x-api-key", api_key)
                .header("anthropic-version", "2023-06-01")
                .json(&json!({ "model": model, "max_tokens": 2048, "system": system, "messages": msgs }))
                .send()
                .await
                .map_err(|e| format!("Couldn't reach Claude: {}", e.without_url()))?;
            let v: serde_json::Value =
                resp.json().await.map_err(|e| e.without_url().to_string())?;
            if let Some(err) = v["error"]["message"].as_str() {
                return Err(format!("Claude: {err}"));
            }
            // The answer can come in several blocks (and not always text
            // first): join every text block instead of reading only the first.
            let text: String = v["content"]
                .as_array()
                .map(|a| a.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join(""))
                .unwrap_or_default();
            if text.trim().is_empty() {
                let why = v["stop_reason"].as_str().unwrap_or("unknown");
                let kinds: Vec<&str> = v["content"].as_array().map(|a| a.iter().filter_map(|b| b["type"].as_str()).collect()).unwrap_or_default();
                return Err(format!("Claude sent no text (stop reason: {why}; blocks: {})", if kinds.is_empty() { "none".into() } else { kinds.join(", ") }));
            }
            Ok(text)
        }
        "gemini" => {
            let system = messages
                .iter()
                .find(|m| m.role == "system")
                .map(|m| m.content.clone())
                .unwrap_or_default();
            let contents: Vec<_> = messages
                .iter()
                .filter(|m| m.role != "system")
                .map(|m| {
                    let role = if m.role == "assistant" { "model" } else { "user" };
                    json!({ "role": role, "parts": [{ "text": m.content }] })
                })
                .collect();
            // The key goes in a header only. In the URL it was echoed by every
            // reqwest error ("error sending request for url (...?key=...)")
            // straight into the UI and the chat history.
            let url = format!(
                "https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent"
            );
            let mut body = json!({
                "contents": contents,
                "generationConfig": { "maxOutputTokens": 2048 },
            });
            if !system.is_empty() {
                body["systemInstruction"] = json!({ "parts": [{ "text": system }] });
            }
            let resp = client
                .post(url)
                .header("x-goog-api-key", api_key)
                .json(&body)
                .send()
                .await
                .map_err(|e| format!("Couldn't reach Gemini: {}", e.without_url()))?;
            let v: serde_json::Value =
                resp.json().await.map_err(|e| e.without_url().to_string())?;
            if let Some(err) = v["error"]["message"].as_str() {
                return Err(format!("Gemini: {err}"));
            }
            Ok(v["candidates"][0]["content"]["parts"][0]["text"]
                .as_str()
                .unwrap_or("")
                .to_string())
        }
        _ => Err("Unknown provider. Add its key in Settings.".into()),
    }
}

/// One question whose answer must follow `schema` (a JSON Schema object with
/// `additionalProperties: false` everywhere). Returns the JSON text.
///
/// Claude: structured outputs (`output_config.format`), so the reply is
/// always valid JSON in that shape. OpenAI / OpenRouter: `response_format`
/// json_schema (strict). Gemini: JSON mime type. A model that rejects the
/// format option is asked again without it (the prompt still describes it).
pub async fn chat_json(
    provider: &str,
    api_key: &str,
    model: &str,
    system: &str,
    user: &str,
    schema_name: &str,
    schema: &serde_json::Value,
) -> Result<String, String> {
    let client = reqwest::Client::new();
    let model = if model.is_empty() { default_model(provider) } else { model };
    match provider {
        "anthropic" => {
            let resp = client
                .post("https://api.anthropic.com/v1/messages")
                .header("x-api-key", api_key)
                .header("anthropic-version", "2023-06-01")
                .json(&json!({
                    "model": model,
                    // Room for the model's own thinking plus the answer: with
                    // 2048 the thinking could use it all and leave no text.
                    "max_tokens": 16000,
                    "system": system,
                    "messages": [{ "role": "user", "content": user }],
                    "output_config": { "format": { "type": "json_schema", "schema": schema } }
                }))
                .send()
                .await
                .map_err(|e| format!("Couldn't reach Claude: {}", e.without_url()))?;
            let v: serde_json::Value = resp.json().await.map_err(|e| e.without_url().to_string())?;
            if let Some(err) = v["error"]["message"].as_str() {
                return Err(format!("Claude: {err}"));
            }
            let stop = v["stop_reason"].as_str().unwrap_or("");
            if stop == "refusal" {
                return Err("Claude declined to answer this question".into());
            }
            if stop == "max_tokens" {
                return Err("Claude's answer was cut off (too long); no trade".into());
            }
            let text: String = v["content"]
                .as_array()
                .map(|a| a.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join(""))
                .unwrap_or_default();
            if text.trim().is_empty() {
                return Err(format!("Claude sent no text (stop reason: {})", if stop.is_empty() { "unknown" } else { stop }));
            }
            Ok(text)
        }
        "openai" | "openrouter" => {
            let url = if provider == "openrouter" { "https://openrouter.ai/api/v1/chat/completions" } else { "https://api.openai.com/v1/chat/completions" };
            let messages = json!([{ "role": "system", "content": system }, { "role": "user", "content": user }]);
            let mut body = json!({
                "model": model,
                "messages": messages,
                "max_tokens": 4000,
                "response_format": { "type": "json_schema", "json_schema": { "name": schema_name, "strict": true, "schema": schema } }
            });
            for attempt in 0..2 {
                let resp = client
                    .post(url)
                    .bearer_auth(api_key)
                    .json(&body)
                    .send()
                    .await
                    .map_err(|e| format!("Couldn't reach {}: {}", label(provider), e.without_url()))?;
                let v: serde_json::Value = resp.json().await.map_err(|e| e.without_url().to_string())?;
                if let Some(err) = v["error"]["message"].as_str() {
                    if attempt == 0 && err.to_ascii_lowercase().contains("response_format") {
                        body.as_object_mut().unwrap().remove("response_format");
                        continue;
                    }
                    return Err(format!("{}: {err}", label(provider)));
                }
                let text = v["choices"][0]["message"]["content"].as_str().unwrap_or("").to_string();
                if text.trim().is_empty() {
                    return Err(format!("{} sent no text (finish reason: {})", label(provider), v["choices"][0]["finish_reason"].as_str().unwrap_or("unknown")));
                }
                return Ok(text);
            }
            Err(format!("{} gave no answer", label(provider)))
        }
        "gemini" => {
            let url = format!("https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent");
            let body = json!({
                "contents": [{ "role": "user", "parts": [{ "text": user }] }],
                "systemInstruction": { "parts": [{ "text": system }] },
                "generationConfig": { "maxOutputTokens": 4000, "responseMimeType": "application/json" },
            });
            let resp = client
                .post(url)
                .header("x-goog-api-key", api_key)
                .json(&body)
                .send()
                .await
                .map_err(|e| format!("Couldn't reach Gemini: {}", e.without_url()))?;
            let v: serde_json::Value = resp.json().await.map_err(|e| e.without_url().to_string())?;
            if let Some(err) = v["error"]["message"].as_str() {
                return Err(format!("Gemini: {err}"));
            }
            let text: String = v["candidates"][0]["content"]["parts"]
                .as_array()
                .map(|a| a.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join(""))
                .unwrap_or_default();
            if text.trim().is_empty() {
                return Err(format!("Gemini sent no text (finish reason: {})", v["candidates"][0]["finishReason"].as_str().unwrap_or("unknown")));
            }
            Ok(text)
        }
        _ => Err("Unknown provider. Add its key in Settings.".into()),
    }
}

