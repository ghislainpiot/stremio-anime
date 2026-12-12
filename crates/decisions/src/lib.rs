//! Ask one bounded question or decode a structured OpenRouter chat reply.
//! Callers own the runtime, concurrency limits and acceptance policy.

mod wire;

use reqwest::{StatusCode, header, redirect, retry};
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use std::{collections::BTreeMap, time::Duration};
use tokio::time::timeout;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid model, credentials, deadline or question")]
    InvalidInput,
    #[error("request or response exceeds the byte limit")]
    TooLarge,
    #[error("model request timed out")]
    Timeout,
    #[error("HTTP transport failed")]
    Transport,
    #[error("HTTP {status}")]
    Http {
        status: StatusCode,
        retry_after: Option<Duration>,
    },
    #[error("provider returned an error")]
    Provider,
    #[error("model refused the question")]
    Refused,
    #[error("incomplete model response")]
    Incomplete,
    #[error("invalid model response")]
    Malformed,
}

#[derive(Clone, Copy)]
pub struct ChatModel<'a>(pub &'a str);

#[derive(Clone, Copy)]
pub enum Model<'a> {
    Decisions(&'a str),
    Chat(ChatModel<'a>),
}

#[derive(Debug, PartialEq)]
pub enum Choice<'a, T> {
    Pick(&'a T),
    NoMatch,
    Uncertain,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize)]
#[serde(try_from = "f64")]
pub struct Probability(f64);

impl Probability {
    #[must_use]
    pub fn get(self) -> f64 {
        self.0
    }
}

impl TryFrom<f64> for Probability {
    type Error = Error;

    fn try_from(value: f64) -> Result<Self, Error> {
        if (0.0..=1.0).contains(&value) {
            Ok(Self(value))
        } else {
            Err(Error::Malformed)
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Evidence {
    /// Only the selected label's probability, never the model's confidence.
    Native(Option<Probability>),
    Structured,
}

#[derive(Debug, PartialEq)]
pub struct Answer<'a, T> {
    pub choice: Choice<'a, T>,
    pub evidence: Evidence,
}

pub struct Question<'a, 'text, T> {
    instructions: &'text str,
    context: &'text str,
    options: BTreeMap<String, (&'text str, Choice<'a, T>)>,
}

impl<'a, 'text, T> Question<'a, 'text, T> {
    /// The request contains instructions, context and descriptions. Candidate objects stay local.
    ///
    /// # Errors
    /// Requires 1–16 candidates, a task and nonblank descriptions.
    pub fn new(
        instructions: &'text str,
        context: &'text str,
        options: impl IntoIterator<Item = (&'a T, &'text str)>,
    ) -> Result<Self, Error> {
        let mut labels = BTreeMap::new();
        for (i, (candidate, text)) in options.into_iter().enumerate() {
            if i >= 16 || text.trim().is_empty() {
                return Err(Error::InvalidInput);
            }
            labels.insert(format!("c{i}"), (text, Choice::Pick(candidate)));
        }
        if instructions.trim().is_empty() || labels.is_empty() {
            return Err(Error::InvalidInput);
        }
        labels.insert(
            "no_match".into(),
            ("All candidates conflict with the evidence", Choice::NoMatch),
        );
        labels.insert(
            "uncertain".into(),
            ("Insufficient evidence to decide", Choice::Uncertain),
        );

        Ok(Self {
            instructions,
            context,
            options: labels,
        })
    }
}

/// Clones share a connection pool. Dropping a future stops local work but
/// the provider can still charge for a submitted request.
#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    auth: header::HeaderValue,
    budget: Duration,
    base: String,
}

impl Client {
    /// Set a per-call budget. Requests have no automatic retries or redirects.
    ///
    /// # Errors
    /// Rejects empty or invalid credentials, zero budgets and HTTP setup failures.
    pub fn new(key: &str, budget: Duration) -> Result<Self, Error> {
        if key.trim().is_empty() || budget.is_zero() {
            return Err(Error::InvalidInput);
        }
        let mut auth = header::HeaderValue::from_str(&format!("Bearer {key}"))
            .map_err(|_| Error::InvalidInput)?;
        auth.set_sensitive(true);
        let http = reqwest::Client::builder()
            .redirect(redirect::Policy::none())
            .retry(retry::never())
            .build()
            .map_err(|_| Error::Transport)?;
        Ok(Self {
            http,
            auth,
            budget,
            base: "https://openrouter.ai/api".into(),
        })
    }

    /// Resolve the model's label against this question's original objects.
    ///
    /// # Errors
    /// Rejects unknown labels and invalid probabilities. See [`Error`] for call failures.
    pub async fn choose<'a, T: Sync>(
        &self,
        model: Model<'_>,
        question: Question<'a, '_, T>,
    ) -> Result<Answer<'a, T>, Error> {
        timeout(self.budget, self.pick(model, question))
            .await
            .map_err(|_| Error::Timeout)?
    }

    /// Request a strict JSON schema derived from R. Use closed structs with
    /// required fields. The model must support the generated schema.
    ///
    /// # Errors
    /// Returns [`Error`] on request failure, refusal or a Serde mismatch.
    pub async fn structured<R: DeserializeOwned + JsonSchema>(
        &self,
        model: ChatModel<'_>,
        instructions: &str,
        context: &str,
    ) -> Result<R, Error> {
        timeout(self.budget, async {
            let schema = schemars::schema_for!(R);
            self.chat(model, instructions, context, schema.as_value())
                .await
        })
        .await
        .map_err(|_| Error::Timeout)?
    }
}
