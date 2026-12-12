use crate::{Answer, ChatModel, Client, Error, Evidence, Model, Probability, Question};
use reqwest::header;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Duration};

const REQUEST_LIMIT: usize = 64 * 1024;
const RESPONSE_LIMIT: usize = 256 * 1024;

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Native {
    Refusal,
    Choice {
        choice: String,
        probabilities: Option<BTreeMap<String, Probability>>,
    },
}

#[derive(Deserialize)]
struct Completion {
    finish_reason: Option<String>,
    message: Option<Message>,
    error: Option<Value>,
}

#[derive(Deserialize)]
struct Message {
    role: String,
    refusal: Option<String>,
    content: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pick {
    choice: String,
}

fn decode_chat<R: DeserializeOwned>(mut payload: Value) -> Result<R, Error> {
    let [completion]: [Completion; 1] =
        serde_json::from_value(payload.get_mut("choices").ok_or(Error::Malformed)?.take())
            .map_err(|_| Error::Malformed)?;
    if completion.error.is_some() {
        return Err(Error::Provider);
    }
    let message = completion.message.ok_or(Error::Incomplete)?;
    if message.role != "assistant" {
        return Err(Error::Malformed);
    }
    if message.refusal.is_some() || completion.finish_reason.as_deref() == Some("content_filter") {
        return Err(Error::Refused);
    }
    if completion.finish_reason.as_deref() != Some("stop") {
        return Err(Error::Incomplete);
    }
    serde_json::from_str(&message.content.ok_or(Error::Incomplete)?).map_err(|_| Error::Malformed)
}

fn decode_native(mut payload: Value) -> Result<(String, Evidence), Error> {
    let answer = serde_json::from_value(
        payload
            .pointer_mut("/answers/pick")
            .ok_or(Error::Malformed)?
            .take(),
    )
    .map_err(|_| Error::Malformed)?;
    match answer {
        Native::Refusal => Err(Error::Refused),
        Native::Choice {
            choice,
            probabilities,
        } => {
            let probability = probabilities.and_then(|scores| scores.get(&choice).copied());
            Ok((choice, Evidence::Native(probability)))
        }
    }
}

impl<'a, T> Question<'a, '_, T> {
    fn resolve(mut self, label: &str, evidence: Evidence) -> Result<Answer<'a, T>, Error> {
        let (_, choice) = self.options.remove(label).ok_or(Error::Malformed)?;
        Ok(Answer { choice, evidence })
    }
}

impl Client {
    pub(super) async fn pick<'a, T: Sync>(
        &self,
        model: Model<'_>,
        q: Question<'a, '_, T>,
    ) -> Result<Answer<'a, T>, Error> {
        let criteria: BTreeMap<_, _> = q
            .options
            .iter()
            .map(|(key, (text, _))| (key.as_str(), *text))
            .collect();
        let (label, evidence) = match model {
            Model::Decisions(name) => {
                let payload = self.post("alpha/decisions", json!({
                    "model": name, "state": q.context,
                    "questions": {"pick": {"type": "choice", "instructions": q.instructions, "criteria": criteria}}
                })).await?;
                decode_native(payload)?
            }
            Model::Chat(model) => {
                let schema = json!({
                    "type": "object", "additionalProperties": false, "required": ["choice"],
                    "properties": {"choice": {"type": "string", "enum": criteria.keys().collect::<Vec<_>>()}}
                });
                let context = json!({"state": q.context, "options": criteria}).to_string();
                let pick: Pick = self.chat(model, q.instructions, &context, &schema).await?;
                (pick.choice, Evidence::Structured)
            }
        };
        q.resolve(&label, evidence)
    }

    pub(super) async fn chat<R: DeserializeOwned>(
        &self,
        model: ChatModel<'_>,
        instructions: &str,
        context: &str,
        schema: &Value,
    ) -> Result<R, Error> {
        if instructions.trim().is_empty() {
            return Err(Error::InvalidInput);
        }
        let payload = self
            .post(
                "v1/chat/completions",
                json!({
                    "model": model.0, "provider": {"require_parameters": true},
                    "max_tokens": 512,
                    "messages": [
                        {"role": "system", "content": instructions},
                        {"role": "user", "content": context}
                    ],
                    "response_format": {"type": "json_schema", "json_schema": {
                        "name": "answer", "strict": true, "schema": schema
                    }}
                }),
            )
            .await?;
        decode_chat(payload)
    }

    async fn post(&self, route: &str, request: Value) -> Result<Value, Error> {
        if request["model"]
            .as_str()
            .is_none_or(|name| name.trim().is_empty())
        {
            return Err(Error::InvalidInput);
        }
        let body = serde_json::to_vec(&request).map_err(|_| Error::InvalidInput)?;
        if body.len() > REQUEST_LIMIT {
            return Err(Error::TooLarge);
        }
        let mut response = self
            .http
            .post(format!("{}/{route}", self.base))
            .header(header::AUTHORIZATION, self.auth.clone())
            .header(header::CONTENT_TYPE, "application/json")
            .body(body)
            .send()
            .await
            .map_err(|_| Error::Transport)?;
        let status = response.status();
        if !status.is_success() {
            let retry_after = response
                .headers()
                .get(header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok()?.parse().ok())
                .map(Duration::from_secs);
            return Err(Error::Http {
                status,
                retry_after,
            });
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| Error::Transport)? {
            if chunk.len() > RESPONSE_LIMIT - bytes.len() {
                return Err(Error::TooLarge);
            }
            bytes.extend_from_slice(&chunk);
        }
        let envelope: Value = serde_json::from_slice(&bytes).map_err(|_| Error::Malformed)?;
        if !envelope["error"].is_null() {
            return Err(Error::Provider);
        }
        if let Some(usage) = envelope.get("usage") {
            tracing::info!(
                route,
                cost = usage["cost"].as_f64(),
                input = usage["input_tokens"]
                    .as_u64()
                    .or_else(|| usage["prompt_tokens"].as_u64()),
                output = usage["output_tokens"]
                    .as_u64()
                    .or_else(|| usage["completion_tokens"].as_u64()),
                "model usage"
            );
        }
        Ok(envelope)
    }
}

#[cfg(test)]
mod tests;
