//! Open Dot requests run off the window thread. A read is scoped to one chat generation;
//! a write is never retried automatically, even when the response gets lost.
use crate::app::{App, Tick};
use crate::jobs::{Link, Msg};
use crate::state::{Field, What};
use crate::views::topic;
use serde_json::json;
use smooth_core::config::Island;
use smooth_core::dot::{valid_id, DotCfg, History, Page, Pending, Sent, Snapshot, Upload, DEADLINE, MAX_BYTES, MAX_FILES};
use smooth_core::i18n::tr;
use smooth_platform::{audio, util, web};
use std::io::Read;
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub enum Reply {
    Health(Instant, bool),
    State(u64, Option<Snapshot>, bool),
    History(u64, Option<History>),
    Model(bool),
    Sent(String, Option<Sent>),
    Files(Vec<Pending>, Option<&'static str>, bool),
}

fn job(link: &Link, work: impl FnOnce() -> Reply + Send + 'static) {
    let back = link.clone();
    util::thread("Open Dot", move || back.send(Msg::Dot(Box::new(work()))));
}

fn send(cfg: DotCfg, conversation: Option<String>, text: &str, pending: Vec<Pending>) -> Option<Sent> {
    let base = format!("{}/api/dots/{}", cfg.server, cfg.dot);
    let mut attachments = vec![];
    for file in pending {
        let mut data = Vec::new();
        std::fs::File::open(&file.path).ok()?.take(MAX_BYTES + 1).read_to_end(&mut data).ok()?;
        if data.len() as u64 != file.size || file.size > MAX_BYTES {
            return None;
        }
        let reply = web::post_multipart(&format!("{base}/files"), &file.name, &data).ok()?;
        let uploaded: Upload = serde_json::from_str(&reply).ok()?;
        let [attachment] = uploaded.files.as_slice() else { return None };
        attachments.push(json!({"id":attachment.id}));
    }
    let mut body = json!({"text": text.trim(), "attachments": attachments});
    if let Some(id) = conversation {
        body["conversationId"] = json!(id);
    }
    let reply = web::post_json(&format!("{base}/messages"), &body.to_string()).ok()?;
    serde_json::from_str::<Sent>(&reply).ok().filter(|s| valid_id(&s.conversation_id))
}

fn inspect(paths: Vec<String>, dialog: bool) -> Reply {
    let mut files = Vec::new();
    let mut error = None;
    for path in paths {
        if files.len() == MAX_FILES {
            error = Some("Up to 10 files");
            break;
        }
        let path = PathBuf::from(path);
        let Some(meta) = path.metadata().ok().filter(|m| m.is_file()) else {
            error = Some("There is no such file");
            continue;
        };
        if meta.len() > MAX_BYTES {
            error = Some("Up to 25 MB per file");
            continue;
        }
        let Some(name) = path.file_name() else { continue };
        files.push(Pending { name: name.to_string_lossy().into_owned(), size: meta.len(), path });
    }
    Reply::Files(files, error, dialog)
}

impl App {
    fn dot_open(&self) -> bool {
        self.panel() == Some(&What::Widget(Island::OpenDot))
    }
    pub fn dot_demand(&mut self, bar: bool) {
        let dot_id = self.st.cfg.dot.dot.clone();
        if !self.st.cfg.bar.order.contains(&Island::OpenDot) && !self.dot_open() {
            if self.st.dot.engaged.take().is_some() {
                self.cancel(Tick::DotProbe);
                self.cancel(Tick::DotDeadline);
                self.cancel(Tick::DotRead);
                self.st.dot.invalidate();
                self.st.dot.online = false;
                self.st.dot.probe = None;
                self.st.dot.stop_waiting();
            }
            return;
        }
        let visual = self.dot_open() || bar;
        let engaged = visual || self.st.dot.watching(&dot_id);
        let previous = self.st.dot.engaged.replace(engaged);
        if previous != Some(engaged) {
            self.later(Tick::DotProbe, if engaged || previous.is_none() { 0 } else { 20_000 });
        }
        if !engaged {
            self.cancel(Tick::DotRead);
        } else if self.st.dot.online && !self.st.dot.reading && !self.st.dot.busy && !self.waiting(Tick::DotRead) {
            self.after(Tick::DotRead, 0);
        }
    }
    pub fn dot_probe(&mut self) {
        let Some(engaged) = self.st.dot.engaged else { return };
        self.later(Tick::DotProbe, if engaged { 3100 } else { 20_000 });
        if self.st.dot.probe.is_some() {
            return;
        }
        let start = Instant::now();
        self.st.dot.probe = Some(start);
        self.at(Tick::DotDeadline, start + DEADLINE);
        let url = format!("{}/globe.svg", self.st.cfg.dot.server);
        job(&self.link, move || Reply::Health(start, web::probe(&url)));
    }
    pub fn dot_read(&mut self) {
        let panel = self.dot_open();
        let chat = &mut self.st.dot;
        if !chat.online || chat.reading || chat.busy || chat.engaged != Some(true) {
            return;
        }
        chat.reading = true;
        let generation = chat.generation;
        let cfg = &self.st.cfg.dot;
        let history = !chat.fresh && (panel || chat.awaiting.is_some());
        if let Some(id) = chat.conversation.as_ref().filter(|_| panel && chat.next_state.is_some_and(|t| t > Instant::now())) {
            let url = format!("{}/api/conversations/{id}?limit=80", cfg.server);
            job(&self.link, move || Reply::History(generation, web::local_get(&url).ok().and_then(|s| serde_json::from_str(&s).ok())));
        } else {
            let url = cfg.state(chat.conversation.as_deref(), history);
            chat.next_state = Some(Instant::now() + Duration::from_secs(6));
            // A missing dot must not strand the picker. Offer the remaining dots without
            // ever taking their conversation as the requested dot's history.
            let fallback = format!("{}/api/smooth/state?limit=0", cfg.server);
            job(&self.link, move || {
                let state = web::local_get(&url).or_else(|e| if web::missing(&e) { web::local_get(&fallback) } else { Err(e) });
                Reply::State(generation, state.ok().and_then(|s| serde_json::from_str(&s).ok()), history)
            });
        }
    }
    pub fn dot_page(&mut self, page: Page) {
        self.st.dot.page = page;
        self.focus = None;
        self.set_field((page == Page::Chat && self.st.dot.online).then_some(Field::DotMessage));
        self.dirty |= topic::DOT;
    }
    pub fn dot_retry(&mut self) {
        self.st.dot.error = None;
        self.st.dot.next_state = None;
        self.after(Tick::DotProbe, 0);
        self.after(Tick::DotRead, 0);
        self.dirty |= topic::DOT;
    }
    fn dot_has_draft(&mut self) -> bool {
        let draft = !self.st.dot.pending.is_empty() || !self.st.draft(Field::DotMessage).trim().is_empty();
        if draft {
            self.st.dot.error = Some(tr("Remove attachments or send the draft first").into());
            self.dot_page(Page::Chat);
        }
        draft
    }
    pub fn dot_recent(&mut self, id: String) {
        if self.st.dot.busy || self.st.dot.picking || !self.st.dot.conversations.iter().any(|c| c.id == id) || self.dot_has_draft() {
            return;
        }
        self.st.dot.reset_thread(false);
        self.st.dot.conversation = Some(id);
        self.dot_page(Page::Chat);
        self.after(Tick::DotRead, 0);
    }
    pub fn dot_thread(&mut self, id: Option<String>) {
        if self.st.dot.busy || self.st.dot.picking {
            return;
        }
        let fresh = id.is_none();
        if let Some(id) = id {
            if !self.st.dot.dots.iter().any(|d| d.id == id) {
                return;
            }
            if self.dot_has_draft() {
                return;
            }
            self.st.dot.conversations.clear();
            self.set(|c| c.dot.dot = id);
        }
        self.st.dot.reset_thread(fresh);
        self.dot_page(Page::Chat);
        self.after(Tick::DotRead, 0);
    }
    pub fn dot_model(&mut self, model: Option<String>) {
        if self.st.dot.busy || !self.st.dot.online || model.as_ref().is_some_and(|m| !self.st.dot.models.contains(m)) {
            return;
        }
        self.st.dot.busy = true;
        self.st.dot.error = None;
        self.st.dot.invalidate();
        self.dot_page(Page::Chat);
        let cfg = self.st.cfg.dot.clone();
        job(&self.link, move || {
            let body = json!({"id": cfg.dot, "model": model});
            Reply::Model(web::patch_json(&format!("{}/api/dots", cfg.server), &body.to_string()).is_ok())
        });
    }
    pub fn dot_attach(&mut self, paths: Option<Vec<String>>) {
        if self.st.dot.busy || self.st.dot.picking {
            return;
        }
        self.st.dot.picking = true;
        self.st.dot.error = None;
        job(&self.link, move || match paths {
            Some(files) => inspect(files, false),
            None => inspect(crate::pick::files().unwrap_or_default(), true),
        });
    }
    pub fn dot_send(&mut self) {
        let text = self.st.draft(Field::DotMessage).to_string();
        let chat = &mut self.st.dot;
        if chat.busy || chat.picking || !chat.ready || !chat.online || chat.current(&self.st.cfg.dot).is_none() || (text.trim().is_empty() && chat.pending.is_empty()) {
            return;
        }
        let cfg = self.st.cfg.dot.clone();
        let conversation = chat.conversation.clone();
        let files = chat.pending.clone();
        chat.busy = true;
        chat.error = None;
        chat.invalidate();
        self.dirty |= topic::DOT;
        job(&self.link, move || {
            let sent = send(cfg, conversation, &text, files);
            Reply::Sent(text, sent)
        });
    }
    fn dot_read_done(&mut self, ok: bool, changed: bool) {
        self.st.dot.reading = false;
        if !ok && self.st.dot.error.is_none() {
            self.st.dot.next_state = None;
            self.st.dot.error = Some(tr("Could not connect").into());
        } else if ok && self.st.dot.error.as_deref() == Some(tr("Could not connect")) {
            self.st.dot.error = None;
            self.dirty |= topic::DOT;
        }
        if changed || !ok {
            self.dirty |= topic::DOT;
        }
        if self.st.dot.engaged == Some(true) {
            let waiting = self.st.dot.awaiting.is_some();
            let open = self.dot_open() && self.st.dot.conversation.is_some();
            self.after(Tick::DotRead, if waiting || open { 1700 } else { 7500 });
        }
    }
    /// A new answer arrived in the last open chat: chime and wash the bottom of the main screen.
    fn dot_notice(&mut self) {
        let _ = audio::notify_sound();
        let main = self.st.main;
        let (st, motion) = (&self.st, self.motion);
        let mut on_main = false;
        for s in self.screens.iter_mut().filter(|s| s.m.id == main) {
            s.signal(st, motion);
            on_main = true;
        }
        if !on_main {
            if let Some(s) = self.screens.first_mut() {
                s.signal(st, motion);
            }
        }
    }
    pub fn dot_reply(&mut self, reply: Reply) {
        match reply {
            Reply::Health(start, ok) => {
                if self.st.dot.probe != Some(start) {
                    return;
                }
                self.cancel(Tick::DotDeadline);
                if self.st.dot.finish_probe(start, ok, Instant::now()) {
                    self.st.dot.invalidate();
                    self.st.dot.ready = self.st.dot.fresh;
                    if !self.st.dot.online {
                        self.st.dot.stop_waiting();
                    }
                    self.dirty |= topic::DOT;
                    if self.dot_open() {
                        self.dot_page(Page::Chat);
                    }
                    if self.st.dot.online {
                        self.after(Tick::DotRead, 0);
                    }
                }
            }
            Reply::State(g, state, history) if g == self.st.dot.generation => {
                let ok = state.is_some();
                let allow = self.dot_open() || self.st.dot.awaiting.is_some();
                let dot_id = self.st.cfg.dot.dot.clone();
                let (changed, noticed) = match state {
                    Some(mut s) => {
                        if !s.dots.iter().any(|d| d.id == dot_id) {
                            s.conversations.clear();
                            s.conversation_id = None;
                            s.messages.clear();
                        }
                        let changed = self.st.dot.apply(s, history);
                        let noticed = self.st.dot.observe(&dot_id, allow, history);
                        (changed, noticed)
                    }
                    None => (false, false),
                };
                if noticed {
                    self.dot_notice();
                }
                self.dot_read_done(ok, changed || noticed);
            }
            Reply::History(g, history) if g == self.st.dot.generation => {
                let ok = history.is_some();
                let allow = self.dot_open() || self.st.dot.awaiting.is_some();
                let dot_id = self.st.cfg.dot.dot.clone();
                let (changed, noticed) = match history {
                    Some(h) => {
                        let changed = self.st.dot.messages != h.messages;
                        self.st.dot.messages = h.messages;
                        if changed {
                            self.st.dot.next_state = None;
                        }
                        let noticed = self.st.dot.observe(&dot_id, allow, true);
                        (changed, noticed)
                    }
                    None => (false, false),
                };
                if noticed {
                    self.dot_notice();
                }
                self.dot_read_done(ok, changed || noticed);
            }
            Reply::Sent(text, sent) => {
                self.st.dot.busy = false;
                if let Some(sent) = sent {
                    self.st.dot.conversation = Some(sent.conversation_id);
                    self.st.dot.fresh = false;
                    self.st.dot.pending.clear();
                    if self.st.draft(Field::DotMessage) == text {
                        self.st.drafts.insert(Field::DotMessage, Default::default());
                    }
                    self.st.dot.expect_reply();
                    self.st.dot.next_state = None;
                } else {
                    self.st.dot.error = Some(tr("Could not send. Check the chat before trying again.").into());
                }
                self.dirty |= topic::DOT | topic::EDIT;
                self.after(Tick::DotRead, 0);
            }
            Reply::Model(ok) => {
                self.st.dot.busy = false;
                if !ok {
                    self.st.dot.error = Some(tr("Could not change the model").into());
                }
                self.dirty |= topic::DOT;
                self.after(Tick::DotRead, 0);
            }
            Reply::Files(files, mut error, dialog) => {
                self.st.dot.picking = false;
                for file in files {
                    if self.st.dot.pending.len() == MAX_FILES {
                        error = Some("Up to 10 files");
                        break;
                    }
                    if !self.st.dot.pending.iter().any(|p| p.path == file.path) {
                        self.st.dot.pending.push(file);
                    }
                }
                self.st.dot.error = error.map(|e| tr(e).to_string());
                if dialog && self.panel().is_none() {
                    self.open(What::Widget(Island::OpenDot), None, None);
                }
                if self.dot_open() {
                    self.dot_page(Page::Chat);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_and_drop_only_queue_metadata() {
        let path = std::env::current_exe().unwrap().parent().unwrap().join("missing-attachment");
        let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        for dialog in [true, false] {
            let paths = [manifest.clone(), path.clone()].map(|p| p.to_string_lossy().into_owned());
            let Reply::Files(files, error, picker) = inspect(paths.to_vec(), dialog) else { panic!() };
            assert_eq!(picker, dialog);
            assert_eq!(files.len(), 1);
            assert_eq!(files[0].name, "Cargo.toml");
            assert_eq!(files[0].size, manifest.metadata().unwrap().len());
            assert!(error.is_some());
        }
    }
}
