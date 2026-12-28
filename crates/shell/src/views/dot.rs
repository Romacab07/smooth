//! The Open Dot panel: a small chat with a local harness.
//!
//! The head and the composer are fixed; what is between them is one of the pages of
//! [`Page`], painted by [`body`] in strips. Heights are worked out in the same
//! functions from both sides, so that what is declared always fits what is painted.
use crate::state::*;
use crate::ui::*;
use smooth_compose::painter::Shared;
use smooth_compose::{Align, TextStyle};
use smooth_core::color::Color;
use smooth_core::dot::{Attachment, Chat, Dot, Message, Page, Pending, MAX_BYTES, MAX_FILES};
use smooth_core::i18n::tr;
use smooth_core::{rect, Rect};

/// The panel is one size, so that going from page to page does not make it jump.
pub const SIZE: (f32, f32) = (420.0, 620.0);
const W: f32 = SIZE.0;
const H: f32 = SIZE.1;
const PAD: f32 = 18.0;
/// One chip of a file, and the room between the blocks of the history.
const CHIP: f32 = 30.0;
const GAP: f32 = 12.0;
/// The padding inside a card message.
const CARD: f32 = 14.0;
/// Two glyphs of Segoe Fluent Icons that the set of the shell does not have.
const ATTACH: char = '\u{E723}';
const SEND: char = '\u{E724}';

/// The panel, as tall as the screen allows.
pub fn size(ctx: Ctx) -> (f32, f32) {
    (W.min(ctx.w - 24.0), H.min(ctx.h - 90.0))
}

/// The light that says whether Open Dot answers: green when it does, red when it does not.
/// `x` and `y` are the centre.
pub fn led(ui: &mut Ui, x: f32, y: f32, online: bool) {
    let col = if online { ui.c.good } else { ui.c.bad };
    ui.p.circle(x, y, 7.0, col.alpha(if ui.c.dark { 0.20 } else { 0.26 }));
    ui.p.circle(x, y, 3.4, col);
    ui.p.circle(x - 1.0, y - 1.1, 1.05, col.mix(Color::WHITE, 0.65));
}

/// The whole panel: a fixed head, the page in the middle, a fixed composer below.
pub fn draw(ui: &mut Ui) {
    let st = ui.st;
    let cfg = &st.cfg.dot;
    let mut a = ui.p.area().inset(PAD, PAD);

    // The head: the light, the name, and what leads elsewhere.
    let mut head = a.cut_top(30.0);
    a.cut_top(10.0);
    led(ui, a.x + 7.0, head.cy(), st.dot.online);
    let s = ui.spot(rect(a.x - 2.0, head.y, 24.0, 30.0), tr("Open Dot"), 0.0, Act::DotRetry);
    s.detail = if st.dot.online { tr("Connected").into() } else { tr("Disconnected").into() };
    s.glow = None;
    head.cut_left(24.0);
    ui.text(tr("Open Dot"), rect(head.x, head.y + 5.0, head.w, 20.0), 15.0, 600, ui.c.text);
    if st.dot.online {
        let globe = head.cut_right(32.0);
        let add = head.cut_right(32.0);
        let files = head.cut_right(32.0);
        let recent = head.cut_right(32.0);
        ui.icon_button(recent, '\u{E81C}', tr("Recent"), Act::DotPage(if st.dot.page == Page::Recent { Page::Chat } else { Page::Recent }));
        ui.icon_button(globe, g::GLOBE, tr("Open in Open Dot"), Act::Url(st.dot.url(cfg)));
        ui.icon_button(add, g::ADD, tr("New chat"), Act::DotNew);
        ui.icon_button(files, g::FOLDER, tr("Files"), Act::DotPage(if st.dot.page == Page::Files { Page::Chat } else { Page::Files }));
    }
    if !st.dot.online {
        offline(ui, a);
        return;
    }

    // The two selectors.
    let mut row = a.cut_top(44.0);
    a.cut_top(12.0);
    let model = row.cut_right(170.0);
    row.cut_right(8.0);
    dot_button(ui, row, cfg);
    model_button(ui, model, cfg);

    // The composer, fixed below. What comes in from the bottom: the input, why it
    // cannot be used, what would go with the message, what went wrong.
    let input = a.cut_bottom(44.0);
    a.cut_bottom(8.0);
    if st.dot.pending.iter().any(|p| p.size > MAX_BYTES) {
        ui.text(tr("Up to 25 MB per file"), a.cut_bottom(16.0).inset(2.0, 0.0), 11.5, 400, ui.c.warn);
    }
    if st.dot.pending.len() >= MAX_FILES {
        ui.text(tr("Up to 10 files"), a.cut_bottom(16.0).inset(2.0, 0.0), 11.5, 400, ui.c.warn);
    }
    if !st.dot.pending.is_empty() {
        let h = pending_height(ui.p.shared(), &st.dot.pending, a.w);
        pending_chips(ui, a.cut_bottom(h));
    }
    if let Some(e) = &st.dot.error {
        let h = 6.0 + ui.p.height(e, 12.0, 400, a.w).ceil().min(32.0);
        let r = a.cut_bottom(h);
        ui.para(e, rect(r.x, r.y, r.w, r.h - 6.0), 12.0, ui.c.warn);
    }
    a.cut_bottom(12.0);

    // The input row: the words, the paper clip, the send.
    let mut row = input;
    let busy = st.dot.busy;
    let label = if busy { tr("Sending…") } else { tr("Send") };
    let send_w = (ui.p.measure(label, 13.0, 600) + 40.0).max(88.0);
    let send = row.cut_right(send_w);
    row.cut_right(8.0);
    let attach = row.cut_right(44.0);
    row.cut_right(8.0);
    ui.field(row, Field::DotMessage, tr("Write a message…"), None, 13.5);
    ui.icon_button(attach, ATTACH, tr("Attach files"), if st.dot.picking { Act::None } else { Act::DotAttach });
    if busy {
        ui.button(send, None, label, Kind::Quiet, Act::None).glow = None;
    } else if !st.dot.ready || st.dot.picking || st.dot.current(cfg).is_none() || st.draft(Field::DotMessage).trim().is_empty() && st.dot.pending.is_empty() {
        ui.button(send, Some(SEND), label, Kind::Quiet, Act::None).glow = None;
    } else {
        ui.button(send, Some(SEND), label, Kind::Primary, Act::Submit(Field::DotMessage));
    }

    // What the middle shows. Too little room: the head and the composer are enough.
    if a.h < 60.0 {
        return;
    }
    match st.dot.page {
        Page::Chat => {
            let live = st.dot.busy || working(st.dot.current(cfg));
            if st.dot.messages.is_empty() && !live {
                let label = if !st.dot.ready { tr("Loading…") } else { tr("No messages yet") };
                ui.center(label, rect(a.x, a.cy() - 10.0, a.w, 20.0), 13.0, 400, ui.c.faint);
            } else {
                let (_, _, total) = places(&st.dot, cfg, ui.p.shared(), a.w);
                ui.out.body = Some((a, total));
            }
        }
        Page::Recent => {
            if st.dot.conversations.is_empty() {
                ui.empty(a, '\u{E81C}', tr("No messages yet"), "");
            } else {
                ui.out.body = Some((a, 28.0 + st.dot.conversations.len() as f32 * 44.0));
            }
        }
        Page::Dots => {
            if st.dot.dots.is_empty() {
                ui.center(tr("Loading…"), rect(a.x, a.cy() - 10.0, a.w, 20.0), 13.0, 400, ui.c.faint);
            } else {
                ui.out.body = Some((a, 28.0 + st.dot.dots.len() as f32 * 44.0));
            }
        }
        Page::Models => {
            if st.dot.models.is_empty() {
                ui.center(tr("Loading…"), rect(a.x, a.cy() - 10.0, a.w, 20.0), 13.0, 400, ui.c.faint);
            } else {
                ui.out.body = Some((a, 28.0 + (st.dot.models.len() + 1) as f32 * 44.0));
            }
        }
        Page::Files => {
            let n = files_of(&st.dot).len();
            if n == 0 {
                ui.empty(a, g::FILE, tr("Attachments"), "");
            } else {
                ui.out.body = Some((a, 28.0 + n as f32 * 44.0));
            }
        }
    }
}

/// The scrolled part of the panel.
pub fn body(ui: &mut Ui) {
    match ui.st.dot.page {
        Page::Chat => chat(ui),
        Page::Recent => recent(ui),
        Page::Dots => dots(ui),
        Page::Models => models(ui),
        Page::Files => files(ui),
    }
}

/// What shows when the server is not there: what to do about it.
fn offline(ui: &mut Ui, a: Rect) {
    let st = ui.st;
    let q = a.center(a.w - 40.0, 132.0);
    ui.empty(rect(q.x, q.y, q.w, 78.0), g::GLOBE, tr("Open Dot is not running"), tr("Start with pnpm dev"));
    let label = tr("Try again");
    let w = ui.p.measure(label, 13.0, 600) + 40.0;
    ui.button(rect(q.cx() - w / 2.0, q.y + 96.0, w, 34.0), Some(g::REFRESH), label, Kind::Primary, Act::DotRetry);
    if let Some(e) = &st.dot.error {
        let s = short(ui.p.shared(), e, 11.5, 400, q.w - 20.0);
        ui.center(&s, rect(q.x, q.y + 138.0, q.w, 16.0), 11.5, 400, ui.c.faint);
    }
}

/// The dot that answers, and what it is doing. Leads to the dots page.
fn dot_button(ui: &mut Ui, r: Rect, cfg: &smooth_core::dot::DotCfg) {
    let (st, c) = (ui.st, ui.c);
    let chat = &st.dot;
    let open = chat.page == Page::Dots;
    ui.p.fill(r, 12.0, if open { c.well } else { c.card });
    let mut q = r.inset(14.0, 0.0);
    let ch = q.cut_right(22.0);
    ui.p.icon(if open { g::UP } else { g::DOWN }, ch, 11.0, c.dim);
    let name = chat.name(cfg);
    let sub = chat.current(cfg).map_or(if chat.reading { tr("Loading…") } else { tr("Not available") }, dot_status);
    ui.text(&name, rect(q.x, q.y + 5.0, q.w, 20.0), 13.0, 600, c.text);
    ui.text(sub, rect(q.x, q.y + 24.0, q.w, 16.0), 11.5, 400, c.dim);
    let s = ui.spot(r, &name, 12.0, Act::DotPage(if open { Page::Chat } else { Page::Dots }));
    s.detail = sub.into();
    s.tip = Some(tr("Choose a dot").into());
}

/// Which model answers for the dot. Leads to the models page.
fn model_button(ui: &mut Ui, r: Rect, cfg: &smooth_core::dot::DotCfg) {
    let (st, c) = (ui.st, ui.c);
    let chat = &st.dot;
    let open = chat.page == Page::Models;
    ui.p.fill(r, 12.0, if open { c.well } else { c.card });
    let mut q = r.inset(14.0, 0.0);
    let ch = q.cut_right(22.0);
    ui.p.icon(if open { g::UP } else { g::DOWN }, ch, 11.0, c.dim);
    let name = chat.current(cfg).and_then(|d| d.model.clone()).unwrap_or_else(|| tr("Default").into());
    ui.text(&short(ui.p.shared(), &name, 13.0, 600, q.w), rect(q.x, q.y + 5.0, q.w, 20.0), 13.0, 600, c.text);
    ui.text(tr("Model"), rect(q.x, q.y + 24.0, q.w, 16.0), 11.5, 400, c.dim);
    let s = ui.spot(r, tr("Model"), 12.0, Act::DotPage(if open { Page::Chat } else { Page::Models }));
    s.detail = name;
    s.tip = Some(tr("Choose a model").into());
}

/// Every message with the room it takes, the tail of work, and the height of them all.
/// Called twice with the same numbers: once to say how far it scrolls, once to paint.
fn places<'a>(chat: &'a Chat, cfg: &smooth_core::dot::DotCfg, sh: &Shared, w: f32) -> (Vec<Place<'a>>, Option<Rect>, f32) {
    let mut y = 0.0;
    let mut out = Vec::new();
    for (i, m) in chat.messages.iter().enumerate() {
        if i > 0 {
            y += GAP;
        }
        let mut p = Place { m, text: rect(0.0, y, w, 0.0), fill: rect(0.0, y, 0.0, 0.0), chips: rect(0.0, y, w, 0.0), detail: rect(0.0, y, 0.0, 0.0), button: rect(0.0, y, 0.0, 0.0) };
        if let Some(cd) = &m.card {
            // A card: its title, its smaller words, and the way to answer it.
            let q = w - 2.0 * CARD;
            let th = sh.measure(&cd.title, 13.0, 600, Some(q)).1.ceil();
            let dh = cd.detail.as_ref().map_or(0.0, |d| sh.measure(d, 12.0, 400, Some(q)).1.ceil());
            let bw = sh.measure(tr("Open in Open Dot"), 13.0, 600, None).0 + 56.0;
            let h = 12.0 + th + 6.0 + dh + 10.0 + 32.0 + 12.0;
            p.fill = rect(0.0, y, w, h);
            p.text = rect(CARD, y + 12.0, q, th);
            p.detail = rect(CARD, y + 12.0 + th + 6.0, q, dh);
            p.button = rect(CARD, y + h - 12.0 - 32.0, bw.min(q), 32.0);
            y += h;
        } else if m.role == "user" && !m.text.is_empty() {
            // The user's words, in a bubble that hugs them.
            let bw = (w * 0.78).min(300.0);
            let (tw, th) = sh.measure(&m.text, 13.0, 400, Some(bw));
            let (tw, th) = (tw.min(bw), th.ceil());
            p.fill = rect(w - tw - 20.0, y, tw + 20.0, th + 14.0);
            p.text = rect(w - tw - 10.0, y + 7.0, tw, th);
            y += th + 14.0;
        } else {
            // The dot's words, or a notice between them.
            let (size, weight) = if m.role == "activity" || m.role == "system" { (11.5, 400) } else { (13.0, 400) };
            let th = sh.measure(&m.text, size, weight, Some(w)).1.ceil();
            p.text = rect(0.0, y, w, th);
            y += th;
        }
        if !m.attachments.is_empty() {
            let ws: Vec<f32> = m.attachments.iter().map(|a| chip_w(sh, &a.name, a.size, false)).collect();
            let h = match flow(&ws, w).1 {
                0 => 0.0,
                r => r as f32 * CHIP + (r - 1) as f32 * 6.0,
            };
            if h > 0.0 {
                y += 6.0;
                p.chips = rect(0.0, y, w, h);
                y += h;
            }
        }
        out.push(p);
    }
    let live = chat.busy || working(chat.current(cfg));
    let (tail, total) = if live {
        y += 8.0;
        (Some(rect(0.0, y, w, 26.0)), y + 26.0)
    } else {
        (None, y)
    };
    (out, tail, total)
}

/// One block of the history. The parts that a kind of block does not have stay empty.
struct Place<'a> {
    m: &'a Message,
    /// The words, right-aligned for the user, or the title of a card.
    text: Rect,
    /// The bubble of the user or the face of a card; no width: none.
    fill: Rect,
    /// Where the chips of its files go; no height: none.
    chips: Rect,
    /// A card's smaller words.
    detail: Rect,
    /// A card's way out.
    button: Rect,
}

/// The history: who said what, the files that came with it, and the work at the end.
fn chat(ui: &mut Ui) {
    let (st, c) = (ui.st, ui.c);
    let cfg = &st.cfg.dot;
    let chat = &st.dot;
    let w = ui.p.area().w;
    let (list, tail, _) = places(chat, cfg, ui.p.shared(), w);
    let who = chat.name(cfg);
    for p in &list {
        if let Some(cd) = &p.m.card {
            ui.card(p.fill);
            ui.p.text(&cd.title, p.text, TextStyle { size: 13.0, weight: 600, align: Align::Left, color: c.text, wrap: true });
            if let Some(d) = cd.detail.as_ref().filter(|_| p.detail.h > 0.0) {
                ui.para(d, p.detail, 12.0, c.dim);
            }
            ui.button(p.button, Some(g::GLOBE), tr("Open in Open Dot"), Kind::Normal, Act::Url(chat.url(cfg)));
            let s = ui.spot(p.fill, &cd.title, 14.0, Act::Url(chat.url(cfg)));
            s.detail = cd.detail.clone().unwrap_or_default();
        } else if p.fill.w > 0.0 {
            ui.p.fill(p.fill, 14.0, c.accent.alpha(if c.dark { 0.20 } else { 0.13 }));
            ui.p.text(&p.m.text, p.text, TextStyle { size: 13.0, weight: 400, align: Align::Left, color: c.text, wrap: true });
            let s = ui.spot(p.fill, tr("You"), 14.0, Act::None);
            s.detail = p.m.text.clone();
            s.glow = None;
        } else if p.m.role == "dot" {
            ui.para(&p.m.text, p.text, 13.0, c.text);
            let s = ui.spot(p.text, &who, 0.0, Act::None);
            s.detail = p.m.text.clone();
            s.glow = None;
        } else {
            let col = if p.m.role == "activity" { c.faint } else { c.dim };
            ui.para(&p.m.text, p.text, 11.5, col);
        }
        if p.chips.h > 0.0 {
            chips(ui, p.chips, &p.m.attachments, cfg);
        }
    }
    if let Some(t) = tail {
        let label = if chat.busy { tr("Sending…") } else { tr("Working…") };
        ui.p.ring(t.x + 9.0, t.cy(), 4.5, 2.0, 0.3, c.accent, c.track);
        ui.text(label, rect(t.x + 20.0, t.cy() - 9.0, t.w - 20.0, 18.0), 11.5, 400, c.dim);
    }
}

fn recent(ui: &mut Ui) {
    let (st, c) = (ui.st, ui.c);
    let mut a = ui.p.area();
    heading(ui, &mut a, tr("Recent"));
    for chat in &st.dot.conversations {
        let r = a.cut_top(44.0).inset(0.0, 2.0);
        let on = st.dot.conversation.as_ref() == Some(&chat.id);
        ui.p.fill(r, 12.0, if on { c.accent.alpha(0.22) } else { c.card });
        let mut q = r.inset(14.0, 0.0);
        if on {
            ui.p.icon(g::CHECK, q.cut_right(18.0), 12.0, c.accent);
        }
        ui.text(&chat.title, q, 13.0, if on { 600 } else { 400 }, c.text);
        let s = ui.spot(r, &chat.title, 12.0, Act::DotRecent(chat.id.clone()));
        s.role = Role::Radio(on);
        s.tip = Some(chat.title.clone());
    }
}

/// The dots to choose from, the one that answers marked.
fn dots(ui: &mut Ui) {
    let (st, c) = (ui.st, ui.c);
    let cfg = &st.cfg.dot;
    let mut a = ui.p.area();
    heading(ui, &mut a, tr("Choose a dot"));
    for d in &st.dot.dots {
        let r = a.cut_top(44.0).inset(0.0, 2.0);
        let on = d.id == cfg.dot;
        ui.p.fill(r, 12.0, if on { c.accent.alpha(0.22) } else { c.card });
        let mut q = r.inset(14.0, 0.0);
        let stat = dot_status(d);
        let sw = (ui.p.measure(stat, 11.5, 400) + 6.0).min(q.w * 0.6);
        ui.right(stat, q.cut_right(sw), 11.5, 400, if on { c.dim } else { c.faint });
        if on {
            ui.p.icon(g::CHECK, q.cut_right(18.0), 12.0, c.accent);
        }
        let name = short(ui.p.shared(), &d.name, 13.0, if on { 600 } else { 400 }, q.w);
        ui.text(&name, q, 13.0, if on { 600 } else { 400 }, c.text);
        let s = ui.spot(r, &d.name, 12.0, Act::DotSelect(d.id.clone()));
        s.role = Role::Radio(on);
        s.detail = stat.into();
    }
}

/// The models and combos that can answer, the default first.
fn models(ui: &mut Ui) {
    let (st, c) = (ui.st, ui.c);
    let cfg = &st.cfg.dot;
    let sh = ui.p.shared();
    let mut a = ui.p.area();
    heading(ui, &mut a, tr("Choose a model"));
    let cur = st.dot.current(cfg).and_then(|d| d.model.clone());
    // The default, with what that is.
    let r = a.cut_top(44.0).inset(0.0, 2.0);
    let on = cur.is_none();
    ui.p.fill(r, 12.0, if on { c.accent.alpha(0.22) } else { c.card });
    let mut q = r.inset(14.0, 0.0);
    let dflt = short(sh, &st.dot.default_model, 11.5, 400, 130.0);
    let dw = sh.measure(&dflt, 11.5, 400, None).0 + 6.0;
    ui.right(&dflt, q.cut_right(dw), 11.5, 400, c.faint);
    if on {
        ui.p.icon(g::CHECK, q.cut_right(18.0), 12.0, c.accent);
    }
    ui.text(tr("Default"), q, 13.0, if on { 600 } else { 400 }, c.text);
    let s = ui.spot(r, tr("Default"), 12.0, Act::DotModel(None));
    s.role = Role::Radio(on);
    s.tip = Some(st.dot.default_model.clone());
    for m in &st.dot.models {
        let r = a.cut_top(44.0).inset(0.0, 2.0);
        let on = cur.as_deref() == Some(m.as_str());
        ui.p.fill(r, 12.0, if on { c.accent.alpha(0.22) } else { c.card });
        let mut q = r.inset(14.0, 0.0);
        if on {
            ui.p.icon(g::CHECK, q.cut_right(18.0), 12.0, c.accent);
        }
        let name = short(sh, m, 13.0, if on { 600 } else { 400 }, q.w);
        ui.text(&name, q, 13.0, if on { 600 } else { 400 }, c.text);
        let s = ui.spot(r, m, 12.0, Act::DotModel(Some(m.clone())));
        s.role = Role::Radio(on);
    }
}

/// Every file that came by, to take away.
fn files(ui: &mut Ui) {
    let (st, c) = (ui.st, ui.c);
    let cfg = &st.cfg.dot;
    let sh = ui.p.shared();
    let mut a = ui.p.area();
    heading(ui, &mut a, tr("Attachments"));
    for f in files_of(&st.dot) {
        let r = a.cut_top(44.0).inset(0.0, 2.0);
        ui.p.fill(r, 12.0, c.card);
        let mut q = r.inset(14.0, 0.0);
        let sz = file_size(f.size);
        let sw = sh.measure(&sz, 11.5, 400, None).0 + 6.0;
        ui.right(&sz, q.cut_right(sw), 11.5, 400, c.faint);
        ui.p.icon(g::FILE, q.cut_left(24.0).center(22.0, 22.0), 13.0, c.dim);
        q.cut_left(10.0);
        let name = short(sh, &f.name, 13.0, 500, q.w);
        ui.text(&name, q, 13.0, 500, c.text);
        let s = ui.spot(r, &f.name, 12.0, Act::Url(cfg.download(&f.id)));
        s.tip = Some(tr("Download").into());
    }
}

/// The name of a page of choices, at the top of its scroll.
fn heading(ui: &Ui, a: &mut Rect, s: &str) {
    ui.text(s, a.cut_top(28.0).inset(4.0, 0.0), 12.5, 600, ui.c.dim);
}

/// Every file of the conversation, once each.
fn files_of(chat: &Chat) -> Vec<&Attachment> {
    let mut seen: Vec<&str> = Vec::new();
    let mut out = Vec::new();
    for m in &chat.messages {
        for a in &m.attachments {
            if !seen.contains(&a.id.as_str()) {
                seen.push(a.id.as_str());
                out.push(a);
            }
        }
    }
    out
}

pub fn dot_status(d: &Dot) -> &'static str {
    match d.status.as_str() {
        "idle" => tr("Idle"),
        "working" | "running" | "waiting" => tr("Working…"),
        "paused" => tr("Paused"),
        "needs_approval" => tr("Waiting for your permission"),
        "needs_input" => tr("Waiting for your answer"),
        "offline" => tr("Disconnected"),
        _ => tr("Not available"),
    }
}

/// Whether the dot is busy with an answer of its own.
fn working(d: Option<&Dot>) -> bool {
    d.is_some_and(|d| matches!(d.status.as_str(), "working" | "running"))
}

/// Where each width lands when they flow like words, and how many rows they take.
fn flow(ws: &[f32], w: f32) -> (Vec<Rect>, usize) {
    let (mut x, mut y, mut rows) = (0.0, 0.0, 0usize);
    let mut out = Vec::with_capacity(ws.len());
    for c in ws {
        if x > 0.0 && x + c > w {
            x = 0.0;
            y += CHIP + 6.0;
            rows += 1;
        }
        out.push(rect(x, y, *c, CHIP));
        x += c + 6.0;
    }
    (out, if ws.is_empty() { 0 } else { rows + 1 })
}

fn file_size(size: u64) -> String {
    if size < 1024 {
        format!("{size} B")
    } else {
        bytes(size)
    }
}

/// How wide a chip of a file is, with room for a way to take it off or not.
fn chip_w(sh: &Shared, name: &str, size: u64, cross: bool) -> f32 {
    let w = 20.0 + 15.0 + 5.0 + sh.measure(name, 12.0, 500, None).0.ceil().min(128.0) + 5.0 + sh.measure(&file_size(size), 10.5, 400, None).0 + 4.0;
    w + if cross { 22.0 } else { 0.0 }
}

/// A name short enough for `max`, with an ellipsis where it stops.
fn short(sh: &Shared, s: &str, size: f32, weight: u16, max: f32) -> String {
    if sh.measure(s, size, weight, None).0 <= max {
        return s.to_string();
    }
    let mut out = String::new();
    for ch in s.chars() {
        let mut next = out.clone();
        next.push(ch);
        if sh.measure(&next, size, weight, None).0 > max - 10.0 {
            break;
        }
        out = next;
    }
    out.push('…');
    out
}

/// The chips of the files that came with a message: click one to take it.
fn chips(ui: &mut Ui, at: Rect, files: &[Attachment], cfg: &smooth_core::dot::DotCfg) {
    let sh = ui.p.shared();
    let ws: Vec<f32> = files.iter().map(|a| chip_w(sh, &a.name, a.size, false)).collect();
    let (put, _) = flow(&ws, at.w);
    for (a, q) in files.iter().zip(&put) {
        let act = Act::Url(cfg.download(&a.id));
        chip(ui, q.offset(at.x, at.y), &a.name, a.size, act, None);
    }
}

/// The chips of the files waiting to go with the next message, each with a way off.
fn pending_chips(ui: &mut Ui, r: Rect) {
    let (st, c) = (ui.st, ui.c);
    let pending = &st.dot.pending;
    ui.text(tr("Attachments"), rect(r.x, r.y + 2.0, r.w, 16.0), 11.5, 600, c.dim);
    let at = rect(r.x, r.y + 20.0, r.w, (r.h - 20.0).max(0.0));
    let sh = ui.p.shared();
    let ws: Vec<f32> = pending.iter().map(|p| chip_w(sh, &p.name, p.size, true)).collect();
    let (put, _) = flow(&ws, at.w);
    for (i, (p, q)) in pending.iter().zip(&put).enumerate() {
        let act = Act::Reveal(p.path.to_string_lossy().into_owned());
        chip(ui, q.offset(at.x, at.y), &p.name, p.size, act, Some(Act::DotRemove(i)));
    }
}

/// How much room the chips waiting to go take, heading included.
fn pending_height(sh: &Shared, pending: &[Pending], w: f32) -> f32 {
    let ws: Vec<f32> = pending.iter().map(|p| chip_w(sh, &p.name, p.size, true)).collect();
    let rows = flow(&ws, w).1 as f32;
    20.0 + rows * CHIP + (rows - 1.0).max(0.0) * 6.0
}

/// One file as a pill: its name, its size, and a way to take it off.
fn chip(ui: &mut Ui, r: Rect, name: &str, size: u64, act: Act, cross: Option<Act>) {
    let c = ui.c;
    ui.p.fill(r, 9.0, c.card);
    let mut q = r.inset(10.0, 0.0);
    if cross.is_some() {
        q.cut_right(22.0);
    }
    let sz = file_size(size);
    let sw = ui.p.measure(&sz, 10.5, 400) + 4.0;
    ui.right(&sz, q.cut_right(sw), 10.5, 400, c.faint);
    ui.p.icon(g::FILE, q.cut_left(15.0), 11.0, c.dim);
    q.cut_left(5.0);
    ui.text(&short(ui.p.shared(), name, 12.0, 500, q.w), q, 12.0, 500, c.text);
    let s = ui.spot(r, name, 9.0, act);
    s.tip = Some(name.into());
    if let Some(a) = cross {
        // Drawn after the chip, so that the little cross wins the click.
        let x = rect(r.right() - 22.0, r.y, 22.0, r.h);
        ui.p.icon(g::CLOSE, x, 10.0, c.dim);
        let s = ui.spot(x, tr("Remove"), 8.0, a);
        s.tip = Some(name.into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths_flow_into_as_many_rows_as_they_need() {
        let (put, rows) = flow(&[100.0, 200.0, 300.0], 384.0);
        assert_eq!(rows, 2);
        assert_eq!(put.len(), 3);
        assert_eq!(put[2].y, CHIP + 6.0);
        let (_, rows) = flow(&[100.0; 10], 384.0);
        assert_eq!(rows, 4);
        let (_, rows) = flow(&[], 384.0);
        assert_eq!(rows, 0);
    }

    #[test]
    fn every_file_of_the_conversation_is_listed_once() {
        let file = Attachment { id: "f1".into(), name: "a.png".into(), mime: "image/png".into(), size: 12 };
        let m = |a| Message { id: "m".into(), role: "dot".into(), text: String::new(), card: None, attachments: a };
        let chat = Chat { messages: vec![m(vec![file.clone()]), m(vec![file])], ..Default::default() };
        assert_eq!(files_of(&chat).len(), 1);
    }

    #[test]
    fn the_statuses_that_have_words_get_them() {
        let dot = |status: &str| Dot { id: "d".into(), name: "Dot".into(), status: status.into(), activity: None, model: None };
        assert_eq!(dot_status(&dot("idle")), tr("Idle"));
        assert_eq!(dot_status(&dot("working")), tr("Working…"));
        assert_eq!(dot_status(&dot("running")), tr("Working…"));
        assert_eq!(dot_status(&dot("paused")), tr("Paused"));
        assert_eq!(dot_status(&dot("needs_approval")), tr("Waiting for your permission"));
    }
}
