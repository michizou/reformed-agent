// SPDX-License-Identifier: MIT
// See LICENSE and NOTICE for copyright notices and Reformed Agent attribution.

//! Mattermost WebSocket inbound wiring: authenticate, receive posts, gate them
//! the way the Python adapter does, and route them into the gateway.

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use hermes_config::PlatformConfig;
use hermes_core::traits::PlatformAdapter;
use serde_json::Value;
use tracing::{info, warn};

use crate::gateway::{IncomingMessage, IncomingSender};
use crate::Gateway;

use super::{IncomingMattermostMessage, MattermostAdapter};

const STOPPED_RECHECK_DELAY: Duration = Duration::from_millis(500);
const IDENTITY_RETRY_DELAY: Duration = Duration::from_secs(5);
const LISTENER_ERROR_DELAY: Duration = Duration::from_secs(1);
const SEEN_POSTS_LIMIT: usize = 1024;

/// Platform-side inbound rules for Mattermost channels.
///
/// Mirrors the Python adapter's `allowed_channels`, `require_mention` and
/// `free_response_channels` settings. DMs are never mention-gated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MattermostInboundPolicy {
    pub require_mention: bool,
    pub free_response_channels: HashSet<String>,
    pub allowed_channels: HashSet<String>,
}

impl Default for MattermostInboundPolicy {
    fn default() -> Self {
        Self {
            require_mention: true,
            free_response_channels: HashSet::new(),
            allowed_channels: HashSet::new(),
        }
    }
}

impl MattermostInboundPolicy {
    /// Build the policy from the configured `platforms.mattermost` block.
    pub fn from_platform_config(platform: &PlatformConfig) -> Self {
        let require_mention = platform
            .require_mention
            .or_else(|| extra_flag(platform.extra.get("require_mention")))
            .unwrap_or(true);
        Self {
            require_mention,
            free_response_channels: extra_id_set(platform.extra.get("free_response_channels")),
            allowed_channels: extra_id_set(platform.extra.get("allowed_channels")),
        }
    }
}

fn extra_flag(value: Option<&Value>) -> Option<bool> {
    match value? {
        Value::Bool(flag) => Some(*flag),
        Value::String(raw) => {
            let lowered = raw.trim().to_ascii_lowercase();
            if lowered.is_empty() {
                None
            } else {
                Some(!matches!(lowered.as_str(), "false" | "0" | "no" | "off"))
            }
        }
        _ => None,
    }
}

fn extra_id_set(value: Option<&Value>) -> HashSet<String> {
    let mut ids = HashSet::new();
    match value {
        Some(Value::Array(items)) => {
            for item in items {
                if let Some(id) = item.as_str() {
                    let id = id.trim();
                    if !id.is_empty() {
                        ids.insert(id.to_string());
                    }
                }
            }
        }
        Some(Value::String(raw)) => {
            for id in raw
                .split([',', '\n'])
                .map(str::trim)
                .filter(|id| !id.is_empty())
            {
                ids.insert(id.to_string());
            }
        }
        _ => {}
    }
    ids
}

/// Identity of the bot account, fetched from `GET /api/v4/users/me`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MattermostBotIdentity {
    pub user_id: String,
    pub username: String,
}

impl MattermostBotIdentity {
    fn from_me(me: &Value) -> Option<Self> {
        let user_id = me.get("id").and_then(Value::as_str)?.trim();
        if user_id.is_empty() {
            return None;
        }
        let username = me
            .get("username")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        Some(Self {
            user_id: user_id.to_string(),
            username,
        })
    }
}

/// Bounded duplicate guard for redelivered `posted` events.
#[derive(Default)]
struct SeenPosts {
    ids: HashSet<String>,
    order: VecDeque<String>,
}

impl SeenPosts {
    fn is_duplicate(&mut self, post_id: &str) -> bool {
        if !self.ids.insert(post_id.to_string()) {
            return true;
        }
        self.order.push_back(post_id.to_string());
        if self.order.len() > SEEN_POSTS_LIMIT {
            if let Some(oldest) = self.order.pop_front() {
                self.ids.remove(&oldest);
            }
        }
        false
    }
}

fn mention_patterns(identity: &MattermostBotIdentity) -> Vec<String> {
    let mut patterns = Vec::with_capacity(2);
    if !identity.username.is_empty() {
        patterns.push(format!("@{}", identity.username.to_ascii_lowercase()));
    }
    patterns.push(format!("@{}", identity.user_id.to_ascii_lowercase()));
    patterns
}

fn contains_mention(text: &str, patterns: &[String]) -> bool {
    let lowered = text.to_ascii_lowercase();
    patterns.iter().any(|pattern| lowered.contains(pattern))
}

fn strip_mentions(text: &str, patterns: &[String]) -> String {
    let mut remaining = text.to_string();
    loop {
        let lowered = remaining.to_ascii_lowercase();
        let found = patterns
            .iter()
            .filter_map(|pattern| lowered.find(pattern).map(|start| (start, pattern.len())))
            .min_by_key(|(start, _)| *start);
        let Some((start, len)) = found else {
            break;
        };
        remaining.replace_range(start..start + len, "");
    }
    remaining.trim().to_string()
}

fn gateway_inbound_message(
    message: IncomingMattermostMessage,
    identity: &MattermostBotIdentity,
    policy: &MattermostInboundPolicy,
) -> Option<(IncomingMessage, IncomingSender)> {
    if message.user_id == identity.user_id {
        return None;
    }
    let is_dm = message.is_dm;
    let mut text = message.message;
    if !is_dm {
        if !policy.allowed_channels.is_empty()
            && !policy.allowed_channels.contains(&message.channel_id)
        {
            return None;
        }
        let patterns = mention_patterns(identity);
        let mentioned = contains_mention(&text, &patterns);
        if policy.require_mention
            && !policy.free_response_channels.contains(&message.channel_id)
            && !mentioned
        {
            return None;
        }
        if mentioned {
            text = strip_mentions(&text, &patterns);
        }
    }
    let trimmed = text.trim_start();
    if trimmed.len() != text.len() && trimmed.starts_with('/') {
        text = trimmed.to_string();
    }
    Some((
        IncomingMessage {
            platform: "mattermost".to_string(),
            chat_id: message.channel_id,
            user_id: message.user_id,
            text,
            message_id: Some(message.post_id),
            thread_id: message.thread_id,
            is_dm,
        },
        IncomingSender {
            is_bot: message.is_bot,
            is_forwarded: false,
        },
    ))
}

impl MattermostAdapter {
    /// Receive Mattermost posts while the adapter is running and hand each one
    /// to `on_message`. Waits for `start()` after a stop and re-authenticates
    /// after a fatal WebSocket error.
    pub async fn run_inbound_loop<F>(&self, policy: MattermostInboundPolicy, mut on_message: F)
    where
        F: FnMut(IncomingMessage, IncomingSender) + Send,
    {
        let mut identity: Option<MattermostBotIdentity> = None;
        let mut seen = SeenPosts::default();
        loop {
            if !self.is_running() {
                identity = None;
                tokio::time::sleep(STOPPED_RECHECK_DELAY).await;
                continue;
            }
            if identity.is_none() {
                match self.get_me().await {
                    Ok(me) => match MattermostBotIdentity::from_me(&me) {
                        Some(found) => {
                            info!(
                                "Mattermost authenticated as @{} ({})",
                                found.username, found.user_id
                            );
                            identity = Some(found);
                        }
                        None => {
                            warn!("Mattermost /users/me response has no user id; retrying");
                            tokio::time::sleep(IDENTITY_RETRY_DELAY).await;
                            continue;
                        }
                    },
                    Err(err) => {
                        warn!(error = %err, "Mattermost authentication check failed; retrying");
                        tokio::time::sleep(IDENTITY_RETRY_DELAY).await;
                        continue;
                    }
                }
            }
            let Some(current) = identity.clone() else {
                continue;
            };
            let mut seen_posts = std::mem::take(&mut seen);
            let result = self
                .ws_loop(|message| {
                    if seen_posts.is_duplicate(&message.post_id) {
                        return;
                    }
                    if let Some((incoming, sender)) =
                        gateway_inbound_message(message, &current, &policy)
                    {
                        on_message(incoming, sender);
                    }
                })
                .await;
            seen = seen_posts;
            if let Err(err) = result {
                warn!(error = %err, "Mattermost WebSocket listener stopped");
                identity = None;
                tokio::time::sleep(LISTENER_ERROR_DELAY).await;
            }
        }
    }

    /// Route Mattermost posts into the gateway while the adapter is running.
    pub async fn poll_gateway(&self, gateway: Arc<Gateway>, policy: MattermostInboundPolicy) {
        let (tx, mut rx) =
            tokio::sync::mpsc::unbounded_channel::<(IncomingMessage, IncomingSender)>();
        let routes = tokio::spawn(async move {
            while let Some((incoming, sender)) = rx.recv().await {
                if let Err(err) = gateway.route_message_from_sender(&incoming, sender).await {
                    tracing::warn!("Failed to route mattermost message: {}", err);
                }
            }
        });
        self.run_inbound_loop(policy, move |incoming, sender| {
            let _ = tx.send((incoming, sender));
        })
        .await;
        routes.abort();
    }
}

#[cfg(test)]
#[path = "inbound_tests.rs"]
mod tests;
