//! Wire format and state of the local Open Dot client.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub const MAX_BYTES: u64 = 25 * 1024 * 1024;
pub const MAX_FILES: usize = 10;
pub const DEADLINE: Duration = Duration::from_millis(1600);
const SERVER: &str = "http://127.0.0.1:3100";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DotCfg {
    pub server: String,
    pub dot: String,
}
impl Default for DotCfg {
    fn default() -> Self {
        Self { server: SERVER.into(), dot: "dot_yunipi".into() }
    }
}

pub fn valid_id(id: &str) -> bool {
    (1..=200).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

impl DotCfg {
    pub fn repair(&mut self) {
        // Pin the origin for both the native client and links passed to the browser.
        self.server = SERVER.into();
        if !valid_id(&self.dot) {
            self.dot = Self::default().dot;
        }
    }
    pub fn download(&self, file: &str) -> String {
        if valid_id(file) {
            format!("{}/api/files/{file}?download=1", self.server)
        } else {
            self.server.clone()
        }
    }
    pub fn state(&self, conversation: Option<&str>, history: bool) -> String {
        let mut url = format!("{}/api/smooth/state?dotId={}", self.server, self.dot);
        if let Some(id) = conversation.filter(|id| valid_id(id)) {
            url.push_str(&format!("&conversationId={id}"));
        }
        if !history {
            url.push_str("&limit=0");
        }
        url
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Page {
    #[default]
    Chat,
    Recent,
    Dots,
    Models,
    Files,
}
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Dot {
    pub id: String,
    pub name: String,
    pub status: String,
    pub activity: Option<String>,
    pub model: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct Attachment {
    pub id: String,
    pub name: String,
    pub mime: String,
    pub size: u64,
}
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Card {
    pub title: String,
    pub detail: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Message {
    pub id: String,
    pub role: String,
    pub text: String,
    pub card: Option<Card>,
    #[serde(default, deserialize_with = "attachments")]
    pub attachments: Vec<Attachment>,
}
fn attachments<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Attachment>, D::Error> {
    Ok(Option::deserialize(d)?.unwrap_or_default())
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub dots: Vec<Dot>,
    pub models: Vec<String>,
    pub default_model: String,
    #[serde(default)]
    pub conversations: Vec<Conversation>,
    pub conversation_id: Option<String>,
    pub messages: Vec<Message>,
}
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Conversation {
    pub id: String,
    pub title: String,
}
#[derive(Deserialize)]
pub struct History {
    pub messages: Vec<Message>,
}
#[derive(Deserialize)]
pub struct Upload {
    pub files: Vec<Attachment>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sent {
    pub conversation_id: String,
}
#[derive(Clone, Debug)]
pub struct Pending {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
}

#[derive(Default)]
pub struct Chat {
    pub page: Page,
    pub online: bool,
    pub probe: Option<Instant>,
    pub dots: Vec<Dot>,
    pub models: Vec<String>,
    pub default_model: String,
    pub conversation: Option<String>,
    pub conversations: Vec<Conversation>,
    pub ready: bool,
    pub messages: Vec<Message>,
    pub pending: Vec<Pending>,
    pub error: Option<String>,
    pub busy: bool,
    pub picking: bool,
    pub fresh: bool,
    pub generation: u64,
    pub reading: bool,
    pub next_state: Option<Instant>,
    pub engaged: Option<bool>,
    /// The id of the last reply already seen in the open chat.
    pub seen_reply: Option<String>,
    /// Whether the messages of the current chat have been read at least once.
    pub baseline: bool,
    /// A message was sent from here and its answer has not been announced yet.
    pub awaiting: Option<Instant>,
    pub saw_busy: bool,
}
impl Chat {
    pub fn current(&self, cfg: &DotCfg) -> Option<&Dot> {
        self.dots.iter().find(|d| d.id == cfg.dot)
    }
    pub fn name(&self, cfg: &DotCfg) -> String {
        self.current(cfg).map_or_else(
            || {
                let id = cfg.dot.trim_start_matches("dot_");
                let mut chars = id.chars();
                chars.next().map_or_else(|| cfg.dot.clone(), |first| format!("{}{}", first.to_ascii_uppercase(), chars.as_str()))
            },
            |d| d.name.clone(),
        )
    }
    pub fn url(&self, cfg: &DotCfg) -> String {
        let mut url = format!("{}/dots/{}", cfg.server, cfg.dot);
        if let Some(id) = &self.conversation {
            url.push_str(&format!("?c={id}"));
        }
        url
    }
    /// Only a timely success from the latest health request can turn the light on.
    pub fn finish_probe(&mut self, started: Instant, success: bool, now: Instant) -> bool {
        if self.probe != Some(started) {
            return false;
        }
        self.probe = None;
        let was = self.online;
        self.online = success && now.duration_since(started) <= DEADLINE;
        was != self.online
    }
    /// The latest finished reply a message list carries: the dot's words or a card.
    fn last_reply(messages: &[Message]) -> Option<String> {
        messages.iter().rev().find(|m| m.role == "card" || (m.role == "dot" && (!m.text.trim().is_empty() || !m.attachments.is_empty()))).map(|m| m.id.clone())
    }
    /// Whether the dot is still working on an answer.
    pub fn active(&self, dot_id: &str) -> bool {
        self.dots.iter().any(|d| d.id == dot_id && matches!(d.status.as_str(), "working" | "running"))
    }
    pub fn watching(&self, dot_id: &str) -> bool {
        self.awaiting.is_some() || self.active(dot_id)
    }
    /// Remember what was already answered right before sending a message.
    pub fn expect_reply(&mut self) {
        self.seen_reply = Self::last_reply(&self.messages);
        self.baseline = true;
        self.awaiting = Some(Instant::now());
        self.saw_busy = false;
    }
    pub fn stop_waiting(&mut self) {
        self.awaiting = None;
        self.saw_busy = false;
    }
    /// Look for a new finished reply in the loaded messages. Only a reply whose dot is no
    /// longer working counts; streaming text is left alone until it is complete.
    pub fn observe(&mut self, dot_id: &str, allow: bool, has_history: bool) -> bool {
        let active = self.active(dot_id);
        if active {
            self.saw_busy = true;
        }
        if has_history {
            let newest = Self::last_reply(&self.messages);
            if !self.baseline {
                self.seen_reply = newest;
                self.baseline = true;
            } else if !active && newest != self.seen_reply {
                let noticed = allow && newest.is_some();
                self.seen_reply = newest;
                if noticed {
                    self.awaiting = None;
                    self.saw_busy = false;
                    return true;
                }
            }
        }
        if !active && (self.saw_busy || self.awaiting.is_some_and(|t| t.elapsed() > Duration::from_secs(600))) {
            self.awaiting = None;
            self.saw_busy = false;
        }
        false
    }
    pub fn invalidate(&mut self) {
        self.generation += 1;
        self.reading = false;
        self.next_state = None;
    }
    pub fn reset_thread(&mut self, fresh: bool) {
        self.invalidate();
        self.page = Page::Chat;
        self.fresh = fresh;
        self.ready = fresh;
        self.conversation = None;
        self.messages.clear();
        self.error = None;
        self.seen_reply = None;
        self.baseline = false;
        self.awaiting = None;
        self.saw_busy = false;
    }
    pub fn apply(&mut self, mut state: Snapshot, include_history: bool) -> bool {
        state.dots.retain(|d| valid_id(&d.id));
        state.models.retain(|s| !s.is_empty() && s.len() <= 200);
        state.conversations.retain(|c| valid_id(&c.id));
        let mut changed = self.dots != state.dots || self.models != state.models || self.default_model != state.default_model || self.conversations != state.conversations;
        self.conversations = state.conversations;
        self.dots = state.dots;
        self.models = state.models;
        self.default_model = state.default_model;
        if include_history && !self.fresh && state.conversation_id.as_deref().is_none_or(valid_id) {
            // A deleted chat can cause the API to fall back to another conversation.
            // Keep a pending draft out of that conversation.
            if self.conversation.is_some() && self.conversation != state.conversation_id {
                self.reset_thread(true);
                return true;
            }
            changed |= !self.ready || self.conversation != state.conversation_id || self.messages != state.messages;
            self.ready = true;
            self.conversation = state.conversation_id;
            self.messages = state.messages;
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn links_stay_local() {
        let mut cfg = DotCfg { server: "http://127.0.0.1@outside.invalid".into(), dot: "../other".into() };
        cfg.repair();
        assert_eq!(cfg, DotCfg::default());
        assert_eq!(cfg.download("//host"), SERVER);
        assert_eq!(cfg.download("file_1"), format!("{SERVER}/api/files/file_1?download=1"));
        assert!(!cfg.state(Some("a&b"), true).contains('&'));
        assert!(cfg.state(None, false).ends_with("&limit=0"));
    }
    #[test]
    fn stale_responses_cannot_light_the_bar() {
        let now = Instant::now();
        let mut c = Chat { probe: Some(now), ..Default::default() };
        assert!(!c.online);
        assert!(!c.finish_probe(now, true, now + DEADLINE + Duration::from_millis(1)));
        c.probe = Some(now);
        assert!(c.finish_probe(now, true, now));
        c.probe = Some(now + DEADLINE);
        assert!(c.finish_probe(now + DEADLINE, false, now + DEADLINE));
        assert!(!c.finish_probe(now, true, now));
        assert!(!c.online);
    }
    #[test]
    fn empty_draft_stays_separate_from_existing_chat() {
        let state = || {
            serde_json::from_str(r#"{"models":["omniroute:combo"],"dots":[],"defaultModel":"main","conversationId":"conv_1","messages":[{"id":"m","text":"hi","role":"dot","attachments":null}]}"#)
                .unwrap()
        };
        let mut c = Chat::default();
        c.apply(state(), false);
        assert!(!c.ready);
        assert!(c.apply(state(), true));
        assert!(c.ready);
        assert_eq!(c.messages.len(), 1);
        let mut metadata = state();
        metadata.messages.clear();
        assert!(!c.apply(metadata, false));
        assert_eq!(c.messages.len(), 1);
        c.reset_thread(true);
        assert!(!c.apply(state(), true));
        assert!(c.messages.is_empty() && c.conversation.is_none());
        assert_eq!(c.models, ["omniroute:combo"]);
        c.reset_thread(false);
        assert!(!c.ready);
        c.conversation = Some("conv_deleted".into());
        assert!(c.apply(state(), true));
        assert!(c.messages.is_empty() && c.fresh && c.conversation.is_none());
    }
    #[test]
    fn replies_notice_once_and_only_after_the_dot_stops_working() {
        let reply = |id: &str, text: &str| Message { id: id.into(), role: "dot".into(), text: text.into(), card: None, attachments: vec![] };
        let mut c = Chat { dots: vec![Dot { id: "d".into(), name: "D".into(), status: "idle".into(), activity: None, model: None }], messages: vec![reply("m1", "old")], ..Default::default() };
        assert!(!c.observe("d", true, true));
        assert_eq!(c.seen_reply.as_deref(), Some("m1"));
        c.expect_reply();
        assert!(c.watching("d"));
        c.dots[0].status = "working".into();
        c.messages.push(reply("m2", "streaming"));
        assert!(!c.observe("d", true, true));
        c.dots[0].status = "idle".into();
        assert!(c.observe("d", true, true));
        assert!(!c.watching("d"));
        assert_eq!(c.seen_reply.as_deref(), Some("m2"));
        assert!(!c.observe("d", true, true));
        c.messages.push(Message { id: "c1".into(), role: "card".into(), text: "Approve?".into(), card: None, attachments: vec![] });
        assert!(!c.observe("d", false, true));
        assert_eq!(c.seen_reply.as_deref(), Some("c1"));
    }
    #[test]
    fn metadata_without_history_does_not_set_a_baseline() {
        let mut c = Chat { dots: vec![Dot { id: "d".into(), name: "D".into(), status: "working".into(), activity: None, model: None }], ..Default::default() };
        assert!(!c.observe("d", true, false));
        assert!(!c.baseline);
        assert!(c.watching("d"));
        c.expect_reply();
        assert!(!c.observe("d", true, false));
        assert!(c.awaiting.is_some());
        c.dots[0].status = "idle".into();
        assert!(!c.observe("d", true, false));
        assert!(c.awaiting.is_none());
        c.reset_thread(false);
        assert!(c.awaiting.is_none() && !c.baseline && c.seen_reply.is_none());
    }
}
