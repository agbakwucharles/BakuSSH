//! Seams between the core and the desktop shell, so the core can be tested without a window.

use crate::{
    error::{AppError, Result},
    secrets::Secret,
};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tokio::sync::oneshot;
use zeroize::Zeroizing;

pub trait EventSink: Send + Sync {
    fn emit(&self, event: &str, payload: Value);
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostKeyPrompt {
    pub host: String,
    pub port: u16,
    pub key_type: String,
    pub fingerprint: String,
    pub other_types: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostKeyDecision {
    Reject,
    Once,
    Always,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretPrompt {
    /// password | passphrase | interactive | sudo
    pub kind: &'static str,
    pub title: String,
    pub message: String,
    pub echo: bool,
    pub can_save: bool,
}

pub struct SecretAnswer {
    pub value: Secret,
    pub save: bool,
}

#[async_trait]
pub trait Prompter: Send + Sync {
    async fn host_key(&self, prompt: HostKeyPrompt) -> HostKeyDecision;
    async fn secret(&self, prompt: SecretPrompt) -> Option<SecretAnswer>;
}

/// What the UI sends back for a prompt.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptReply {
    #[serde(default)]
    pub decision: Option<HostKeyDecision>,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub save: bool,
}

/// Asks the user through UI events and waits for `answer`.
pub struct PromptBroker {
    sink: Arc<dyn EventSink>,
    pending: Mutex<HashMap<String, oneshot::Sender<PromptReply>>>,
}

/// Removes the prompt from the UI if the waiting side goes away first.
struct Pending<'a> {
    broker: &'a PromptBroker,
    id: String,
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        self.broker.pending.lock().unwrap().remove(&self.id);
        self.broker.sink.emit("prompt-closed", json!({ "id": self.id }));
    }
}

impl PromptBroker {
    pub fn new(sink: Arc<dyn EventSink>) -> Self {
        Self { sink, pending: Mutex::default() }
    }
    async fn ask(&self, prompt_type: &str, prompt: Value) -> Option<PromptReply> {
        let id = crate::models::new_id();
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id.clone(), tx);
        let _guard = Pending { broker: self, id: id.clone() };
        self.sink.emit("prompt", json!({ "id": id, "type": prompt_type, "prompt": prompt }));
        rx.await.ok()
    }
    pub fn answer(&self, id: &str, reply: PromptReply) -> Result<()> {
        self.pending
            .lock()
            .unwrap()
            .remove(id)
            .ok_or_else(|| AppError::not_found("This prompt is no longer active"))?
            .send(reply)
            .map_err(|_| AppError::cancelled())
    }
}

#[async_trait]
impl Prompter for PromptBroker {
    async fn host_key(&self, prompt: HostKeyPrompt) -> HostKeyDecision {
        self.ask("host_key", json!(prompt)).await.and_then(|r| r.decision).unwrap_or(HostKeyDecision::Reject)
    }
    async fn secret(&self, prompt: SecretPrompt) -> Option<SecretAnswer> {
        let reply = self.ask("secret", json!(prompt)).await?;
        Some(SecretAnswer { value: Zeroizing::new(reply.value?), save: reply.save })
    }
}
