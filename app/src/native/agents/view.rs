//! Clawd's panel: his stage on the left, his session beside him, a message field below; requests take the column.
use super::super::{
    Input,
    anim::Prop,
    hand,
    panel::{self, DeleteButton, EDGE, HEAD_Y, HeadButton, Painter, Part, SearchField},
};
use super::*;
use gfx::{Text, rgb};
use windows::Win32::{
    Graphics::{
        Direct2D::{Common::D2D_RECT_F, D2D1_ANTIALIAS_MODE_ALIASED, D2D1_ELLIPSE, ID2D1DeviceContext, ID2D1LinearGradientBrush, ID2D1PathGeometry1, ID2D1SolidColorBrush},
        DirectWrite::{DWRITE_LINE_METRICS, DWRITE_WORD_WRAPPING_WRAP, IDWriteFactory6, IDWriteInlineObject},
    },
    UI::Input::KeyboardAndMouse::{GetFocus, GetKeyState},
};
use windows::core::Result;
/// The panel's width (narrower than the others); Clawd's spot and the column beside it.
pub(crate) const W: f32 = 360.;
const TOP: f32 = 47.;
const STAGE_W: f32 = 96.;
const STAGE_H: f32 = 92.;
const COL_X: f32 = EDGE + STAGE_W + 8.;
const COL_W: f32 = W - EDGE - COL_X;
/// Clawd in his panel: 3.5 DIPs a pixel.
const HERO: f32 = 3.5;
/// A question's top part (Clawd and the question), the room its options may take below, and their descriptions' line.
const ASK_H: f32 = 64.;
const OPTIONS_H: f32 = 160.;
const DESC_H: f32 = 13.;
/// How long a picked answer is seen lit before it is sent.
pub(super) const SEND_MS: f64 = 260.;
/// How long what the column shows takes to go when something else takes its place.
const SWAP_MS: f64 = 90.;
/// The lines of a command or change shown at once.
const CODE_LINES: usize = 5;
/// The lines of a plan, and of the last reply opened up, shown at once: as many as pebl's window has room for.
const PLAN_LINES: usize = 7;
const REPLY_LINES: usize = 7;
/// The changed files, and the agents at work, listed at once.
const LIST_ROWS: usize = 4;
const PAGE_ROWS: usize = 7;
/// Opening or folding the reply, the message box rides on the glass's edge this long (its spring has settled by then).
const SLIDE_MS: f64 = 1200.;
/// The room of the line under his feet (its 12 and the gap over it), seen while he is pointed at.
const TAG_H: f32 = 21.;
/// That, made whole device pixels, so his blocks are all one size.
fn hero() -> f32 {
    let px = gfx::foreground_pixel();
    (HERO / px).ceil() * px
}
/// Clawd's room beside the clock: the countdown's divider gap, then his 16 columns at the largest pixel size.
pub(super) const GAP: f32 = 19. * 0.9;
const ACCENT: [f32; 3] = [0xd9 as f32 / 255., 0x77 as f32 / 255., 0x57 as f32 / 255.];
const ICON_CHAT: &str = "M4 5h16v11H9l-5 4z";
const ICON_SEND: &str = "M12 19V5M6 11l6-6 6 6";
const ICON_OUT: &str = "M8 16L16 8M9.5 8H16v6.5";
const ICON_MORE: &str = "M6 9.5l6 6 6-6";
const ICON_NEXT: &str = "M9.5 6l6 6-6 6";
const ICON_STOP: &str = "M7.5 7.5h9v9h-9z";
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Action {
    Close,
    /// The header's "Claude Code": the session's window to the front, as the media title opens its player.
    Reveal,
    Field,
    /// Clawd himself: he shows his pebble trick.
    Pet,
    Select(usize),
    Send,
    /// Open the last reply up, or fold it.
    Unfold,
    /// Copy the last reply.
    Copy,
    /// Open the page of files changed; show one in its folder.
    Files,
    File(usize),
    /// Open the page of the other sessions.
    Others,
    /// The message waiting for Claude to stop: back in the box to edit, or thrown away.
    Edit,
    Unqueue,
    /// Stop Claude at its next step.
    Stop,
    Option(usize),
    /// 1 allow, 3 allow and save the rules offered, -1 deny, 0 leave it to the chat, 2 send the answer.
    Reply(i8),
}
/// `s` broken into lines `width` wide in `font`, as DirectWrite wraps it: between words, mid-word only for a word
/// too long for a line.
fn wrap(dw: &IDWriteFactory6, font: &Font, s: &str, width: f32) -> Result<Vec<String>> {
    let t = font.layout(dw, s)?;
    let wide: Vec<u16> = s.encode_utf16().collect();
    let mut n = 0;
    // SAFETY: a live layout; the second call gets a buffer of the count the first reported.
    let metrics = unsafe {
        t.layout.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
        t.layout.SetMaxWidth(width)?;
        let _ = t.layout.GetLineMetrics(None, &mut n);
        let mut m = vec![DWRITE_LINE_METRICS::default(); n as usize];
        t.layout.GetLineMetrics(Some(&mut m), &mut n)?;
        m
    };
    let mut at = 0;
    Ok(metrics
        .iter()
        .map(|l| {
            let end = (at + l.length as usize).min(wide.len());
            let line = String::from_utf16_lossy(&wide[at..end]).trim_end().to_owned();
            at = end;
            line
        })
        .collect())
}
/// The `most` lines of `s` on show from `scroll` (kept within it). A last line ending in "…" has more below.
fn page(dw: &IDWriteFactory6, font: &Font, s: &str, width: f32, most: usize, scroll: &mut usize) -> Result<Vec<String>> {
    let all = wrap(dw, font, s, width)?;
    *scroll = (*scroll).min(all.len().saturating_sub(most));
    let more = *scroll + most < all.len();
    let mut shown: Vec<String> = all.into_iter().skip(*scroll).take(most).collect();
    if more && let Some(last) = shown.last_mut() {
        last.push_str(if last.is_empty() { "…" } else { " …" });
    }
    Ok(shown)
}
/// Markdown as plain text: its marks go, its lists get bullets.
pub(super) fn plain(md: &str) -> String {
    let mut out = String::new();
    for l in md.lines().filter(|l| !l.trim_start().starts_with("```")) {
        let body = l.trim_start();
        let indent = &l[..l.len() - body.len()];
        let text = body.trim_start_matches('#');
        let text = if text.len() < body.len() && text.starts_with(' ') { text.trim_start() } else { body };
        let (mark, text) = match text.strip_prefix("- ").or(text.strip_prefix("* ")) {
            Some(t) => ("\u{2022} ", t),
            None => ("", text),
        };
        // Never two blank lines in a row.
        if !(text.is_empty() && (out.is_empty() || out.ends_with("\n\n"))) {
            out += &format!("{indent}{mark}{}\n", text.replace("**", "").replace('`', ""));
        }
    }
    out.trim_end().to_owned()
}
/// Minutes and hours, as said beside a state: " · 12m" (nothing under a minute).
pub(super) fn clock(t: std::time::Duration) -> String {
    match t.as_secs() / 60 {
        0 => String::new(),
        m @ 1..60 => format!(" · {m}m"),
        m => format!(" · {}h {}m", m / 60, m % 60),
    }
}
/// Exactly what saving the rules Claude Code offers would allow, and for how long. None: nothing offered, or something
/// pebl can't put in words (that is for the chat).
pub(super) fn always(q: &Request) -> Option<String> {
    let offers = q.rules.as_array().filter(|a| !a.is_empty())?;
    let scope = &offers[0]["destination"];
    let mut parts = vec![];
    for o in offers {
        if o["destination"] != *scope {
            return None;
        }
        match o["type"].as_str()? {
            "addRules" if o["behavior"] == "allow" => {
                for r in o["rules"].as_array()? {
                    let tool = r["toolName"].as_str()?;
                    parts.push(match (tool, r["ruleContent"].as_str()) {
                        (_, None) => format!("every {} call", tool_name(tool)),
                        ("Bash" | "PowerShell", Some(c)) if q.input["command"] == c => "this exact command".into(),
                        ("Bash" | "PowerShell", Some(c)) => c.into(),
                        ("Read", Some(c)) => format!("reading {c}"),
                        ("Edit", Some(c)) => format!("editing {c}"),
                        (_, Some(c)) => format!("{} {c}", tool_name(tool)),
                    });
                }
            }
            "addDirectories" => {
                for d in o["directories"].as_array()? {
                    parts.push(format!("work in {}", d.as_str()?));
                }
            }
            "setMode" if o["mode"] == "acceptEdits" => parts.push("all edits".into()),
            _ => return None,
        }
    }
    let scope = match scope.as_str()? {
        "session" => "for this session",
        "localSettings" | "projectSettings" => "always in this project",
        "userSettings" => "always, everywhere",
        _ => return None,
    };
    (!parts.is_empty()).then(|| format!("Allow {} · {scope}", parts.join(", ")).replace(['\n', '\r'], " "))
}
/// The bin at a queued message's right end.
fn bin(r: Rect) -> Rect {
    Rect::new(r.x + r.w - 24., r.y + 4., 20., 20.)
}
fn options(v: &Value) -> &[Value] {
    v["options"].as_array().map_or(&[], Vec::as_slice)
}
/// What a permission request asks, in words, and what it would run or change.
pub(super) fn ask(q: &Request) -> (String, String) {
    let (title, mut detail): (String, String) = match q.tool.as_str() {
        "Bash" | "PowerShell" => ("Run this command?".into(), q.input["command"].as_str().unwrap_or_default().into()),
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => {
            let path = q.input["file_path"].as_str().or(q.input["notebook_path"].as_str()).unwrap_or_default();
            let mut detail = path.to_owned();
            for edit in q.input["edits"].as_array().map_or(std::slice::from_ref(&q.input), Vec::as_slice) {
                for (mark, key) in [('\u{2212}', "old_string"), ('+', "new_string"), ('+', "content"), ('+', "new_source")] {
                    for l in edit[key].as_str().unwrap_or_default().lines() {
                        detail.push_str(&format!("\n{mark} {l}"));
                    }
                }
            }
            (format!("Edit {}?", Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or("a file")), detail)
        }
        "WebFetch" => ("Open this page?".into(), q.input["url"].as_str().unwrap_or_default().into()),
        "ExitPlanMode" => ("Approve this plan?".into(), plain(q.input["plan"].as_str().unwrap_or_default())),
        "WebSearch" => ("Search the web?".into(), q.input["query"].as_str().unwrap_or_default().into()),
        tool => (format!("Use {}?", tool_name(tool)), serde_json::to_string_pretty(&q.input).unwrap_or_default()),
    };
    // Tabs as wide as code has them, not as text does.
    detail = detail.replace('\t', "    ");
    // A whole file's text would be laid out again on every scroll.
    if let Some((at, _)) = detail.char_indices().nth(6000) {
        detail.truncate(at);
        detail.push_str("\nCut here: read the rest in chat");
    }
    (title, detail)
}
/// A tool as people read it: a plugin's (mcp__server__tool) by its server and name.
fn tool_name(tool: &str) -> String {
    tool.strip_prefix("mcp__").unwrap_or(tool).replacen("__", " · ", 1)
}
/// A session's state in words, and its colour (0: plain).
pub(super) fn describe(s: &Session) -> (&'static str, u32) {
    if s.stopping {
        return ("Stopped", 0);
    }
    if s.waiting_in_app() && s.queue.is_empty() {
        return ("Needs you in Claude Code", pet::AMBER);
    }
    match s.pose() {
        "Editing" => ("Editing files", 0xe58a6b),
        "Web" => ("Browsing the web", 0xe58a6b),
        "Agents" => ("Running agents", 0xe58a6b),
        "Working" if matches!(s.tool.as_str(), "Bash" | "PowerShell") => ("Running a command", 0xe58a6b),
        "Working" if s.tool == "Read" => ("Reading a file", 0xe58a6b),
        "Compacting" => ("Compacting its context", 0xe58a6b),
        "Question" => ("Has a question", pet::AMBER),
        "Permission" => ("Needs your OK", pet::AMBER),
        "Thinking" => ("Thinking", 0xe58a6b),
        "Working" => ("Working", 0xe58a6b),
        "Searching" => ("Searching", 0xe58a6b),
        "Tool failed" => ("A tool failed · carrying on", pet::RED),
        "Error" => (
            match s.failure.as_str() {
                "limit" => "Usage limit reached",
                "overloaded" => "Claude is overloaded · try again",
                "auth" => "Signed out of Claude",
                "billing" => "Billing problem",
                _ => "Stopped by an error",
            },
            pet::RED,
        ),
        "Done" => ("Done", pet::GREEN),
        _ => ("Waiting for you", 0),
    }
}
struct Row {
    r: Rect,
    a: Action,
    k: usize,
    title: Text,
    /// What an option means, under its label.
    sub: Vec<Text>,
    /// The question takes one answer: a round marker, and a click sends it.
    one: bool,
    chosen: bool,
    key: HeadButton,
}
struct Btn {
    r: Rect,
    a: Action,
    label: Option<Text>,
    /// 0 quiet, 1 normal, 2 primary, 3 a line of text with an arrow.
    tone: u8,
    key: HeadButton,
}
/// A usage ring in the header: its left edge, how full (0..1), its colour, its label, and its arc.
struct Meter {
    x: f32,
    color: u32,
    label: Text,
    arc: Option<ID2D1PathGeometry1>,
}
struct Fonts {
    head: Font,
    name: Font,
    state: Font,
    body: Font,
    /// The line under Clawd.
    tag: Font,
    /// What an option means.
    desc: Font,
    /// A command or a change.
    code: Font,
    btn: Font,
    ellipsis: Option<IDWriteInlineObject>,
}
struct Icons {
    chat: ID2D1PathGeometry1,
    send: ID2D1PathGeometry1,
    out: ID2D1PathGeometry1,
    check: ID2D1PathGeometry1,
    stop: ID2D1PathGeometry1,
    more: ID2D1PathGeometry1,
    next: ID2D1PathGeometry1,
    copy: ID2D1PathGeometry1,
    bin: ID2D1PathGeometry1,
}
pub(super) struct Scene {
    /// The field row's top, or the content's end without one.
    bottom: f32,
    stage_h: f32,
    open: bool,
    head: Part,
    stage: Part,
    col: Part,
    foot: Part,
    enter: [Prop; 4],
    /// What the column shows (session, request, question of it): when that changes in place, the old fades out before the
    /// new is laid out (`swap`: when), so the glass starts to grow or shrink with neither on it.
    shown: Option<(String, u64, usize)>,
    pub(super) swap: Option<f64>,
    /// Where Clawd stands on his stage: he glides when his room changes.
    ground: Prop,
    back: HeadButton,
    /// The title as a link (lift, press, underline), and where its underline sits.
    title_key: HeadButton,
    title_under: f32,
    underline: std::cell::RefCell<Option<ID2D1LinearGradientBrush>>,
    field: Option<SearchField>,
    field_visible: bool,
    /// A message would be copied for the app instead of sent (no waiter): the arrow points out.
    waiting: bool,
    icons: Option<Icons>,
    fonts: Option<Fonts>,
    title: Option<Text>,
    /// The column's text: layout, x, y, colour.
    lines: Vec<(Text, f32, f32, u32)>,
    pub(super) inset: Option<Rect>,
    /// What the session is doing, as last said (session, words, colour, detail, at work), and since when: words at work
    /// stay `HOLD_MS`, however fast the tools change. `unsaid`: newer ones wait; `posing`: for his next pose too.
    pub(super) said: Option<(String, String, u32, String, bool)>,
    said_at: f64,
    unsaid: bool,
    posing: bool,
    /// Those lines, and the ones they replace, crossfading.
    saying: Vec<(Text, f32, f32, u32)>,
    was: Vec<(Text, f32, f32, u32)>,
    fade: Prop,
    /// The changed files have the panel to themselves; he steps out meanwhile.
    page: bool,
    away: Prop,
    /// The inset's own lines: the last reply (folded, only the first is seen) or the agents at work; whether it opens and
    /// folds, and its button.
    reply: Vec<Text>,
    foldable: bool,
    reply_key: HeadButton,
    /// The reply was copied: its box lit, fading.
    pub(super) flash: Prop,
    /// The queued message's bin.
    unqueue: DeleteButton,
    /// When what is over the message box last changed height in place.
    slid: f64,
    rows: Vec<Row>,
    buttons: Vec<Btn>,
    meters: Vec<Meter>,
    /// The session's model and effort under Clawd while he is pointed at (`pet_key`), and its left edge.
    engine: Option<(Text, f32)>,
    pet_key: HeadButton,
    /// How many more requests wait behind this one, before "Answer in chat", and its left edge.
    more: Option<(Text, f32)>,
    /// The title in orange: the app itself waits on the user.
    title_alert: bool,
    /// Clawd's pose on the stage, since when (ms), and its frame.
    pub(super) pose: (&'static str, f64),
    pub(super) frame: usize,
    /// When the panel last opened (ms): he hops onto his spot as it arrives.
    opened: f64,
    blink: bool,
    /// The minutes the session on show has been at work.
    minutes: u64,
    /// The pill's label and its colour, kept after it goes (`alert_on` false) so it fades with the room it leaves.
    pub(super) alert: Option<(Text, u32)>,
    pub(super) alert_on: bool,
}
impl Default for Scene {
    fn default() -> Self {
        Self {
            bottom: TOP + STAGE_H + 8.,
            stage_h: STAGE_H,
            open: false,
            head: panel::part(-6., 0.96),
            stage: panel::part(10., 0.9),
            col: panel::part(8., 0.96),
            foot: panel::part(8., 0.96),
            enter: std::array::from_fn(|_| Prop::new(0.)),
            shown: None,
            swap: None,
            ground: Prop::new(0.),
            back: HeadButton::new(),
            title_key: HeadButton::new(),
            title_under: 0.,
            underline: std::cell::RefCell::new(None),
            field: None,
            field_visible: false,
            waiting: false,
            icons: None,
            fonts: None,
            title: None,
            lines: vec![],
            inset: None,
            reply: vec![],
            said: None,
            said_at: 0.,
            unsaid: false,
            posing: false,
            saying: vec![],
            was: vec![],
            fade: Prop::new(1.),
            page: false,
            away: Prop::new(0.),
            foldable: false,
            reply_key: HeadButton::new(),
            flash: Prop::new(0.),
            unqueue: DeleteButton::new(),
            slid: f64::MIN,
            rows: vec![],
            buttons: vec![],
            meters: vec![],
            engine: None,
            pet_key: HeadButton::new(),
            more: None,
            title_alert: false,
            pose: ("", 0.),
            frame: 0,
            opened: f64::MIN,
            blink: false,
            minutes: 0,
            alert: None,
            alert_on: false,
        }
    }
}
impl Scene {
    pub(super) fn blur(&mut self, now: f64) {
        if let Some(f) = &mut self.field {
            f.window_focused = false;
            f.blur(now)
        }
    }
    /// Clawd first, then what he is doing, then the field.
    fn transition(&mut self, on: bool, now: f64) {
        if self.open == on {
            return;
        }
        self.open = on;
        (self.shown, self.swap) = (None, None);
        if !on {
            self.blur(0.);
        }
        let parts = [&mut self.stage, &mut self.head, &mut self.col, &mut self.foot];
        if on {
            self.opened = now;
            for (p, delay) in parts.into_iter().zip([170., 230., 260., 330.]) {
                panel::part_in(p, delay, now);
            }
            self.enter = std::array::from_fn(|i| panel::row_enter(i + 2, now));
        } else {
            for p in parts {
                panel::part_out(p, now);
            }
        }
    }
    /// Where he stands: centred in his room; over a question's options, at its foot.
    fn standing(&self) -> f32 {
        let stage = self.stage_rect();
        if stage.h < STAGE_H { stage.y + stage.h } else { stage.y + (stage.h + 10. * hero()) / 2. }
    }
    fn stage_rect(&self) -> Rect {
        Rect::new(EDGE, TOP, STAGE_W, self.stage_h)
    }
    /// The message box across the foot, its send (or stop) button inside its right end, as the search boxes hold theirs.
    fn field_rect(&self) -> Rect {
        Rect::new(EDGE, self.bottom, W - 2. * EDGE, 28.)
    }
    fn send_rect(&self) -> Rect {
        Rect::new(W - EDGE - 26., self.bottom + 2., 24., 24.)
    }
    /// The header title's box (none before the first layout).
    fn title_rect(&self) -> Option<Rect> {
        let back = panel::back_rect();
        self.title.as_ref().map(|t| Rect::new(back.x + back.w + 10., HEAD_Y + 3., t.width, 24.))
    }
    fn hit(&self, x: f32, y: f32) -> Option<Action> {
        if panel::back_rect().contains(x, y) {
            return Some(Action::Close);
        }
        if !self.page && self.title_rect().is_some_and(|r| r.contains(x, y)) {
            return Some(Action::Reveal);
        }
        // On its way out, what is still seen answers nothing: a click must not land on the request that replaces it.
        if self.swap.is_some() {
            return None;
        }
        if let Some(b) = self.buttons.iter().find(|b| b.r.contains(x, y)) {
            return Some(b.a);
        }
        if let Some(r) = self.rows.iter().find(|r| r.r.contains(x, y)) {
            return Some(if r.a == Action::Edit && bin(r.r).contains(x, y) { Action::Unqueue } else { r.a });
        }
        if self.foldable && self.inset.is_some_and(|r| r.contains(x, y)) {
            return Some(Action::Unfold);
        }
        if !self.page && self.stage_rect().contains(x, y) {
            return Some(Action::Pet);
        }
        (self.field_visible && self.field_rect().contains(x, y)).then_some(Action::Field)
    }
    fn pointer(&mut self, hot: Option<Action>, down: Option<Action>, now: f64) {
        self.back.aim(Action::Close, hot, down, now);
        self.title_key.aim(Action::Reveal, hot, down, now);
        self.reply_key.aim(Action::Unfold, hot, down, now);
        self.pet_key.aim(Action::Pet, hot, down, now);
        self.unqueue.key.aim(Action::Unqueue, hot, down, now);
        for b in &mut self.buttons {
            b.key.aim(b.a, hot, down, now)
        }
        for r in &mut self.rows {
            r.key.aim(r.a, hot, down, now)
        }
    }
}
/// A pose's frame at `now`, and when the next one is due (None: it holds still).
/// A busy scene (thinking, a tool at work) shows at least this long before the next busy one. Tool calls come in bursts
/// (measured 2026-12-20: 83 % of state changes lasted under 0.3 s) and he flickered between scenes.
const HOLD_MS: f64 = 2000.;

/// When the busy scene `from` (shown since its time) may give way to busy scene `to`; None: at once. What needs the
/// user (a question, a permission, done, an error) and waking or sleeping never wait. His pebble trick he finishes,
/// unless Claude asks something.
pub(super) fn held(from: (&str, f64), to: &str, now: f64) -> Option<f64> {
    let busy = |p: &str| matches!(p, "Thinking" | "Working" | "Editing" | "Web" | "Searching" | "Agents" | "Tool failed" | "Compacting" | "Coffee");
    // His coffee he finishes too, while Claude works.
    if from.0 == "Coffee" && busy(to) {
        let end = from.1 + pet::COFFEE_MS;
        return (now < end).then_some(end);
    }
    if from.0 == "Hello" {
        let end = from.1 + pet::HELLO_MS;
        return (!matches!(to, "Question" | "Permission") && now < end).then_some(end);
    }
    (from.0 != to && busy(from.0) && busy(to) && now < from.1 + HOLD_MS).then_some(from.1 + HOLD_MS)
}

fn frame(pose: (&str, f64), now: f64) -> (usize, Option<f64>) {
    let k = ((now - pose.1).max(0.) / pet::FRAME_MS) as usize;
    (k, pet::moving(pose.0, k).then(|| pose.1 + (k + 1) as f64 * pet::FRAME_MS))
}
impl Companions {
    pub(crate) fn height(&self) -> f32 {
        let end = if self.scene.field_visible { self.scene.bottom + 28. } else { self.scene.bottom };
        end + panel::BOTTOM
    }
    pub(crate) fn animating(&self, now: f64) -> bool {
        let s = &self.scene;
        // The title breathes while the app waits on the user.
        (s.open && s.title_alert)
            || [&s.head, &s.stage, &s.col, &s.foot].into_iter().any(|v| panel::part_moving(v, now))
            || s.enter.iter().any(|r| r.moving(now))
            || s.ground.moving(now)
            || s.back.moving(now)
            || s.title_key.moving(now)
            || s.reply_key.moving(now)
            || s.pet_key.moving(now)
            || s.flash.moving(now)
            || s.fade.moving(now)
            || s.away.moving(now)
            || s.unqueue.moving(now)
            || s.buttons.iter().any(|b| b.key.moving(now))
            || s.rows.iter().any(|r| r.key.moving(now))
            || s.field.as_ref().is_some_and(|f| f.moving(now))
    }
    /// Room Clawd takes on the idle pill (0 without a session).
    pub(crate) fn width(&self) -> f32 {
        let u = self.unit;
        let bubble = matches!(self.pose.0, "Question" | "Permission" | "Tool failed" | "Error");
        match (self.pose.0, &self.scene.alert) {
            ("", _) => 0.,
            (_, Some((t, _))) if self.scene.alert_on => GAP + 21. * u + 5. + t.width,
            _ if bubble => GAP + 21. * u,
            _ => GAP + 16. * u,
        }
    }
    /// Device lost: the title's underline brush is made again when next painted.
    pub(crate) fn drop_gpu(&self) {
        self.scene.underline.take();
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
/// His panel is opening: once open it takes the keyboard. `keyboard`: by the shortcut, the pointer elsewhere.
    pub(crate) fn summon(&mut self, now: f64, keyboard: bool) {
        self.summon = Some(now);
        self.keyboard |= keyboard;
    }
    /// The island stays open with the pointer away: while his panel opens, and then while its box has the keyboard and
    /// either the shortcut opened it or something is typed. An empty box lets it close like the rest of the island.
    pub(crate) fn keeps_open(&self) -> bool {
        let typed = self.index().is_some_and(|i| {
            let s = &self.items[i];
            !s.draft.trim().is_empty() || s.queue.first().is_some_and(|q| !q.answer.trim().is_empty())
        });
        self.summon.is_some() || (self.open() && self.focused() && (self.keyboard || typed))
    }
    /// Clawd was clicked: his panel opens on the session the user last picked, unless another needs them or the pill's
    /// label speaks of it; with none picked (or that one ended), on the one that needs attention most.
    pub(crate) fn choose(&mut self) -> bool {
        let Some(top) = self.top() else { return false };
        let calls = self.items[top].priority() == 5 || self.scene.alert_on;
        let i = self.items.iter().position(|s| !calls && self.chosen.as_ref() == Some(&s.id)).unwrap_or(top);
        self.pick(i);
        // Opening from the pill: he wakes up (or starts his scene) afresh.
        self.scene.pose = ("", 0.);
        true
    }
    /// Clawd on the idle pill, `left` his left edge and `y` the pill's middle, fading in as the pill makes room.
    #[allow(clippy::too_many_arguments)]
    /// `hover` (0..1): the pointer over him lifts him a device pixel and lights the faint glow a hovered square has.
    pub(crate) fn paint_pets(&self, g: &Gfx, dc: &ID2D1DeviceContext, b: &ID2D1SolidColorBrush, left: f32, y: f32, op: f32, room: f32, right: f32, hover: f32) {
        let pose = if self.pose.0.is_empty() { self.last } else { self.pose.0 };
        if op <= 0. || pose.is_empty() {
            return;
        }
        let u = pet::unit(g.scale);
        let alpha = op * ((room - GAP) / (16. * u)).clamp(0., 1.);
        if alpha <= 0. {
            return;
        }
        // His body (rows 0..10) centred on the pill.
        let (cx, gy) = (left + 8. * u, y + 5. * u - hover.round() / g.scale);
        // His own orange, strong enough to see on the dark pill.
        let glow = hover * alpha;
        if glow > 0. {
            // A soft round light coming off him: ellipses about his middle, stacked outermost first, so it is brightest at
            // him and fades out with no edge. Narrower sideways (7 DIPs past him) so it stays clear of the divider, LEFT_GAP / 2 to his left.
            let centre = gfx::d2d(gfx::Pt { x: cx, y: gy - 4.5 * u });
            for i in 0..8 {
                let o = 14. - 2. * i as f32;
                unsafe {
                    b.SetColor(&gfx::color(ACCENT[0], ACCENT[1], ACCENT[2], 0.045 * glow));
                    dc.FillEllipse(&D2D1_ELLIPSE { point: centre, radiusX: 8. * u + o * 0.5, radiusY: 4.5 * u + o * 0.6 }, b);
                }
            }
        }
        pet::draw(dc, b, pose, self.step, cx, gy, u, g.scale, alpha, false);
        // The label fades in once the pill (its end at `right`, still moving) has room for the whole word, and out as soon as
        // it has not; never drawn past the pill.
        let x = left + 21. * u + 5.;
        if let Some((t, ink)) = &self.scene.alert
            && let shown = (right - 9. - x) / t.width
            && let a = alpha * ((shown - 0.9) / 0.15).clamp(0., 1.)
            && a > 0.
        {
            unsafe {
                b.SetColor(&rgb(*ink, a));
                dc.PushAxisAlignedClip(&D2D_RECT_F { left: x, top: y - 12., right: right - 8., bottom: y + 12. }, D2D1_ANTIALIAS_MODE_ALIASED);
                t.draw(dc, b, x, y - 8.);
                dc.PopAxisAlignedClip();
            }
        }
    }
    pub(crate) fn prepare(&mut self, g: &Gfx, now: f64, blink: f64, hidden: bool) -> (Option<f64>, bool) {
        let mut next = None::<f64>;
        let mut due = |time: f64| next = Some(next.unwrap_or(f64::MAX).min(time.max(now + 1.)));
        let mut redraw = self.dirty;
        let motion = !hidden && setup::enabled(setup::MOTION);
        self.unit = pet::unit(g.scale);
        // An asking tool call about to count as waiting on the user: look again then.
        for left in self.items.iter().filter_map(Session::asking).filter(|&l| l > 0.) {
            due(now + left);
        }
        for s in self.items.iter_mut().filter(|s| s.status == "Compacting") {
            let left = COMPACT_MS - s.at.elapsed().as_secs_f64() * 1000.;
            if left > 0. {
                due(now + left);
            } else {
                s.settle();
                self.dirty = true;
                redraw = true;
            }
        }
        if let Some((at, ..)) = self.sending {
            if now >= at {
                self.send_pick();
                redraw = true;
            } else {
                due(at);
            }
        }
        // The pill shows the session that needs attention most; the stage, the one picked.
        let item = self.top().map(|i| &self.items[i]);
        let state = item.map_or("", Session::scene);
        if self.pose.0 != state && let Some(t) = held(self.pose, state, now) {
            due(t);
        } else if self.pose.0 != state {
            self.pose = (state, now);
            redraw = true;
            // The page of the other sessions says their states.
            self.dirty = true;
            // A prompt only the app shows can't be answered here: it says so, not "Allow?".
            let alert = match state {
                "Question" => Some("Question"),
                "Permission" if item.is_some_and(|s| s.queue.is_empty()) => Some("Needs you"),
                "Permission" => Some("Allow?"),
                "Done" => Some("Done!"),
                _ => None,
            };
            let alert = alert.filter(|_| setup::enabled(setup::BANNERS));
            self.scene.alert_on = alert.is_some();
            if let Some(t) = alert.and_then(|s| Font::new(&g.dwrite, 11.5, 600., 16., false, 0.).ok()?.layout(&g.dwrite, s).ok()) {
                self.scene.alert = Some((t, if state == "Done" { pet::GREEN } else { gfx::T1 }));
            }
            if !state.is_empty() {
                self.last = state;
            }
        }
        let picked = self.index().map(|i| self.items[i].scene());
        let wait = picked.and_then(|p| held(self.scene.pose, p, now));
        if let Some(t) = wait {
            due(t);
        }
        self.scene.posing = wait.is_some();
        if self.scene.unsaid {
            let at = self.scene.said_at + HOLD_MS;
            if now >= at && wait.is_none() {
                self.dirty = true;
                redraw = true;
            } else {
                due(at);
            }
        }
        if let Some(p) = picked
            && wait.is_none()
            && self.scene.pose.0 != p
            && !(p == "Idle" && self.scene.pose.0 == "Awake")
        {
            // The same moment as the pill's when it is the same session's.
            // Waiting for you, he is awake in his panel (asleep only on the pill): opening it wakes him up; a session that
            // goes quiet while you watch just stays awake.
            let woken = if self.scene.pose.0.is_empty() { now } else { now - pet::WAKE as f64 * pet::FRAME_MS };
            self.scene.pose = if p == "Idle" { ("Awake", woken) } else { (p, if p == state { self.pose.1 } else { now }) };
            self.dirty = true;
        }
        for s in [item, self.index().map(|i| &self.items[i])].into_iter().flatten() {
            let age = s.at.elapsed().as_secs_f64() * 1000.;
            if s.lingers() {
                due(now + THINK_MS - age + 1.);
            }
            match s.state() {
                "Done" => due(now + 10000. - age),
                "Tool failed" => due(now + 3000. - age),
                _ => {}
            }
        }
        // How long it has been at work, by the minute, only while it is looked at.
        if self.open()
            && let Some(t) = self.index().map(|i| &self.items[i]).filter(|s| s.busy()).and_then(|s| s.turn)
        {
            let ms = t.elapsed().as_millis() as u64;
            self.dirty |= std::mem::replace(&mut self.scene.minutes, ms / 60_000) != ms / 60_000;
            due(now + (60_000 - ms % 60_000) as f64);
        }
        // Frames only while a shown pose moves (the pill's while closed, the stage's while open).
        let open = self.open();
        let poses = [(&mut self.step, self.pose, !open && !self.pose.0.is_empty()), (&mut self.scene.frame, self.scene.pose, open)];
        for (shown, pose, visible) in poses {
            // Out of sight a pose holds its last frame (the panel fading out keeps him as he was); without motion he rests.
            let (k, then) = if motion && visible {
                frame(pose, now)
            } else if motion {
                (*shown, None)
            } else {
                // Asleep, or standing (a hop begins squashed, his eyes shut).
                (match pose.0 { "Idle" => 6, "Question" | "Permission" => 1, _ => 0 }, None)
            };
            redraw |= *shown != k;
            *shown = k;
            if let Some(t) = then {
                due(t);
            }
        }
        // His panel closing: back on the pill he dozes off again, once the glass has settled into the pill.
        if self.scene.open && !self.open() && self.pose.0 == "Idle" {
            self.pose.1 = now + 750.;
        }
        self.scene.transition(self.open(), now);
        let mut later = false;
        if self.dirty
            && let Some(i) = self.index()
        {
            let s = &self.items[i];
            let shown = Some((s.id.clone(), self.ticket(), s.queue.first().map_or(if self.paged() { if self.listing == Some(Action::Others) { 3 } else { 2 } } else { usize::from(s.replied()) }, |q| q.index)));
            let page = self.paged();
            let v = &mut self.scene;
            let fresh = v.shown.is_none();
            if !fresh && v.shown != shown && v.swap.is_none() {
                v.swap = Some(now + SWAP_MS);
                if page {
                    v.away.set(1., super::super::anim::t(SWAP_MS as f32, super::super::anim::Ease::Ease), now);
                }
                for part in [&mut v.col, &mut v.foot] {
                    part.0.set(0., super::super::anim::t(SWAP_MS as f32, super::super::anim::Ease::Ease), now);
                }
            }
            if let Some(at) = v.swap.filter(|&at| now < at) {
                due(at);
                later = true;
            } else {
                v.shown = shown;
                let (swapped, bottom) = (v.swap.take().is_some(), v.bottom);
                if swapped {
                    panel::part_in(&mut v.col, 40., now);
                    panel::part_in(&mut v.foot, 240., now);
                    v.enter = std::array::from_fn(|i| panel::row_enter(i, now));
                }
                if fresh || swapped {
                    v.said = None;
                }
                if fresh {
                    v.away.snap(f32::from(u8::from(page)));
                } else if !page {
                    v.away.set(0., super::super::anim::t(220., super::super::anim::Ease::EaseOut), now);
                }
                v.page = page;
                let _ = self.layout(g, i, now);
                if fresh || swapped {
                    self.scene.slid = f64::MIN;
                } else if self.scene.bottom != bottom {
                    self.scene.slid = now;
                }
                let to = self.scene.standing();
                if fresh { self.scene.ground.snap(to) } else { self.scene.ground.set(to, super::super::anim::t(360., super::super::anim::Ease::EaseOut), now) }
            }
        }
        // Summoned: once open, the island takes the keyboard, and the field (if shown) the caret.
        if let Some(at) = self.summon {
            if self.open() && self.scene.open {
                if !self.owner.0.is_null() {
                    self.take_keyboard()
                }
                if self.scene.field_visible
                    && let Some(f) = self.scene.field.as_mut()
                {
                    f.window_focused = self.owner.0.is_null() || unsafe { GetFocus() == self.owner };
                    f.focus(now);
                }
                self.summon = None;
                redraw = true;
            } else if now - at > 2500. {
                self.summon = None;
            } else {
                due(now + 50.);
            }
        }
        self.dirty = later;
        if self.open()
            && self.scene.field_visible
            && let Some(f) = &self.scene.field
            && let Some(t) = f.caret_due(now, blink)
        {
            due(t);
            let phase = ((now - f.epoch) / blink).floor() as i64 % 2 == 0;
            redraw |= phase != self.scene.blink;
            self.scene.blink = phase;
        }
        (next, redraw)
    }
    fn layout(&mut self, g: &Gfx, i: usize, now: f64) -> Result<()> {
        let v = &mut self.scene;
        if v.fonts.is_none() {
            let dw = &g.dwrite;
            let body = Font::new(dw, 11., 400., 15., false, 0.)?;
            v.fonts = Some(Fonts {
                ellipsis: unsafe { dw.CreateEllipsisTrimmingSign(&body.format) }.ok(),
                head: Font::new(dw, 13., 600., 17., false, 0.)?,
                name: Font::new(dw, 16., 600., 20., false, 0.)?,
                state: Font::new(dw, 12., 500., 15., false, 0.)?,
                body,
                tag: Font::new(dw, 10., 400., 12., false, 0.)?,
                desc: Font::new(dw, 11., 400., DESC_H, false, 0.)?,
                code: Font::mono(dw, 11., 15.)?,
                btn: Font::new(dw, 12., 500., 16., false, 0.)?,
            });
            let path = |d| gfx::svg_path(&g.factory, d);
            v.icons = Some(Icons { chat: path(ICON_CHAT)?, send: path(ICON_SEND)?, out: path(ICON_OUT)?, check: path(super::super::notes::ICON_DONE)?, stop: path(ICON_STOP)?, more: path(ICON_MORE)?, next: path(ICON_NEXT)?, copy: path(super::super::notes::ICON_COPY)?, bin: path(super::super::clip::ICON_CLEAR)? });
            v.field = Some(SearchField::new(g, "Message Claude")?);
        }
        let (Some(fonts), Some(field)) = (&v.fonts, &mut v.field) else { return Ok(()) };
        let dw = &g.dwrite;
        let s = &self.items[i];
        // The one way to Claude Code, always there; orange while the app itself waits on the user.
        let edited = |n: usize| format!("{n} file{} edited", if n == 1 { "" } else { "s" });
        v.title = Some(fonts.head.layout(dw, &if !v.page { "Claude Code".into() } else if self.listing == Some(Action::Others) { "Other sessions".into() } else { edited(s.files.len()) })?);
        v.title_alert = !v.page && s.waiting_in_app() && s.queue.is_empty();
        v.title_under = HEAD_Y + 6.5 + fonts.head.cap_top + fonts.head.cap_h + 3.;
        v.lines.clear();
        let before = std::mem::take(&mut v.saying);
        v.inset = None;
        v.reply.clear();
        v.foldable = false;
        v.more = None;
        let mut rows = std::mem::take(&mut v.rows);
        let mut buttons = std::mem::take(&mut v.buttons);
        let mut keep = |a: Action| {
            rows.iter()
                .position(|r| r.a == a)
                .map(|j| rows.swap_remove(j).key)
                .or_else(|| buttons.iter().position(|b| b.a == a).map(|j| buttons.swap_remove(j).key))
                .unwrap_or_else(HeadButton::new)
        };
        let button = |a: Action, r: Rect, label: Option<&str>, tone: u8, key: HeadButton, out: &mut Vec<Btn>| -> Result<()> {
            out.push(Btn { r, a, label: label.map(|t| fonts.btn.layout(dw, t)).transpose()?, tone, key });
            Ok(())
        };
        let mut line = |text: &str, font: &Font, x: f32, y: f32, color: u32, width: f32| -> Result<()> {
            let t = font.layout(dw, text)?;
            panel::trim(&t, width, fonts.ellipsis.as_ref());
            v.lines.push((t, x, y, color));
            Ok(())
        };
        let (mut new_buttons, mut new_rows) = (vec![], vec![]);
        let current = s.queue.first();
        let question = current.and_then(Request::question);
        let mut stage_h = STAGE_H;
        match current {
            None if v.page => {
                // The files changed, by name, their folder after it; or the other sessions, their state after it.
                let list: Vec<(Action, &str, &str)> = if self.listing == Some(Action::Others) {
                    let others = self.items.iter().enumerate().filter(|(j, _)| *j != i);
                    // At work is said as just that: its tools change many times a second.
                    let state = |r: &Session| if r.priority() == 5 { "Needs you" } else if r.busy() && !r.stopping { "Working" } else { describe(r).0 };
                    others.map(|(j, r)| (Action::Select(j), r.project(), state(r))).collect()
                } else {
                    s.files.iter().enumerate().map(|(j, f)| (Action::File(j), Path::new(f).file_name().and_then(|n| n.to_str()).unwrap_or(f), Path::new(f).parent().and_then(Path::file_name).and_then(|n| n.to_str()).unwrap_or_default())).collect()
                };
                let wide = W - 2. * EDGE;
                self.scroll = self.scroll.min(list.len().saturating_sub(PAGE_ROWS));
                v.bottom = TOP + 2.;
                for (k, (a, name, about)) in list.into_iter().skip(self.scroll).take(PAGE_ROWS).enumerate() {
                    let title = fonts.btn.layout(dw, name)?;
                    panel::trim(&title, wide * 0.6 - 12., fonts.ellipsis.as_ref());
                    let sub = fonts.desc.layout(dw, about)?;
                    panel::trim(&sub, wide * 0.4 - 32., fonts.ellipsis.as_ref());
                    new_rows.push(Row { r: Rect::new(EDGE, v.bottom, wide, 28.), a, k, title, sub: vec![sub], one: false, chosen: false, key: keep(a) });
                    v.bottom += 32.;
                }
                v.bottom -= 4.;
                v.field_visible = false;
                field.window_focused = false;
                field.blur(now);
            }
            None => {
                let (state, color) = describe(s);
                // Level with him.
                let top = TOP + 16.;
                // The other sessions, after its name: a line that opens their page.
                let mut room = COL_W;
                if self.items.len() > 1 {
                    let label = fonts.body.layout(dw, &format!("{} more", self.items.len() - 1))?;
                    let w = label.width + 28.;
                    room -= w;
                    new_buttons.push(Btn { r: Rect::new(W - EDGE + 8. - w, top + 1., w, 20.), a: Action::Others, label: Some(label), tone: 3, key: keep(Action::Others) });
                }
                line(s.project(), &fonts.name, COL_X, top, gfx::T1, room)?;
                let agents = s.pose() == "Agents" && !s.agents.is_empty() && !s.stopping;
                let state = if agents { format!("Running {} agent{}", s.agents.len(), if s.agents.len() == 1 { "" } else { "s" }) } else { state.to_owned() };
                // Only what the field can't say itself: a notice ("Copied"), what the tool is at.
                let detail = if !s.notice.is_empty() {
                    s.notice.clone()
                } else if s.busy() && !s.stopping && !agents && !matches!(s.state(), "Compacting" | "Thinking") && !s.tool.is_empty() {
                    if s.about.is_empty() { format!("Using {}", tool_name(&s.tool)) } else { s.about.clone() }
                } else {
                    String::new()
                };
                let news = (s.id.clone(), state, color, detail, s.busy() && !s.stopping);
                let old = v.said.as_ref().filter(|o| o.0 == news.0);
                v.unsaid = old.is_some_and(|o| *o != news && o.4 && news.4 && (v.posing || now < v.said_at + HOLD_MS));
                if !v.unsaid && v.said.as_ref() != Some(&news) {
                    if old.is_some() {
                        v.was = before;
                        v.fade.snap(0.);
                        v.fade.set(1., super::super::anim::t(300., super::super::anim::Ease::Ease), now);
                    } else {
                        v.was.clear();
                        v.fade.snap(1.);
                    }
                    (v.said, v.said_at) = (Some(news), now);
                }
                let (state, color, detail) = v.said.as_ref().map(|o| (o.1.as_str(), o.2, o.3.as_str())).unwrap_or_default();
                let time = match s.state() {
                    "Done" => s.took.map(clock),
                    "Idle" if !s.stopping => s.took.map(|t| clock(t).replace(" · ", " · took ")),
                    _ if s.busy() && !s.stopping => s.turn.map(|t| clock(t.elapsed())),
                    _ => None,
                };
                for (text, font, y, ink) in [(format!("{state}{}", time.unwrap_or_default()), &fonts.state, 23., if color == 0 { gfx::T2 } else { color }), (detail.to_owned(), &fonts.body, 40., gfx::T3)] {
                    if !text.is_empty() {
                        let t = font.layout(dw, &text)?;
                        panel::trim(&t, COL_W, fonts.ellipsis.as_ref());
                        v.saying.push((t, COL_X, top + y, ink));
                    }
                }
                // What the turn changed: a line that opens their page.
                if detail.is_empty() && !s.busy() && !s.files.is_empty() {
                    let label = edited(s.files.len());
                    let w = fonts.body.layout(dw, &label)?.width;
                    new_buttons.push(Btn { r: Rect::new(COL_X - 8., top + 37.5, w + 28., 20.), a: Action::Files, label: Some(fonts.body.layout(dw, &label)?), tone: 3, key: keep(Action::Files) });
                }
                v.bottom = TOP + stage_h + 8.;
                let wide = W - 2. * EDGE;
                // The message waiting for Claude to stop.
                if !s.outbox.is_empty() {
                    let text = s.outbox.split_whitespace().collect::<Vec<_>>().join(" ");
                    let title = fonts.btn.layout(dw, &format!("Queued: {}", text.chars().take(120).collect::<String>()))?;
                    panel::trim(&title, wide - 44., fonts.ellipsis.as_ref());
                    new_rows.push(Row { r: Rect::new(EDGE, v.bottom, wide, 28.), a: Action::Edit, k: 3, title, sub: vec![], one: false, chosen: false, key: keep(Action::Edit) });
                    v.bottom += 36.;
                }
                let mut text = vec![];
                if s.replied() {
                    // What Claude last said, across the panel. Its end stays clear for the arrow.
                    let mut said = plain(&s.reply);
                    // A very long one would be laid out again on every scroll.
                    if let Some((at, _)) = said.char_indices().nth(6000) {
                        said.truncate(at);
                        said.push_str("\nCut here: copy it, or read the rest in chat");
                    }
                    text = page(dw, &fonts.body, &said, wide - 40., REPLY_LINES, &mut self.scroll)?;
                    v.foldable = text.len() > 1;
                    if !self.unfolded && v.foldable {
                        text[0].push_str(" …");
                    }
                } else if s.busy() {
                    // Who works for it, by what each was sent to do.
                    let more = s.agents.len().saturating_sub(LIST_ROWS);
                    let shown = if more > 0 { LIST_ROWS - 1 } else { LIST_ROWS };
                    text = s.agents.iter().take(shown).map(|a| a.name.clone()).collect();
                    if more > 0 {
                        text.push(format!("{} more", more + 1));
                    }
                }
                if !text.is_empty() {
                    let lines = if v.foldable && !self.unfolded { 1 } else { text.len() };
                    let inset = Rect::new(EDGE, v.bottom, wide, 12. + 15. * lines as f32);
                    for t in &text {
                        let t = fonts.body.layout(dw, t)?;
                        panel::trim(&t, wide - if v.foldable { 40. } else { 20. }, fonts.ellipsis.as_ref());
                        v.reply.push(t);
                    }
                    if v.foldable && self.unfolded {
                        // Under the arrow.
                        button(Action::Copy, Rect::new(inset.x + inset.w - 26., inset.y + inset.h - 26., 20., 20.), None, 0, keep(Action::Copy), &mut new_buttons)?;
                    }
                    v.inset = Some(inset);
                    v.bottom += inset.h + 8.;
                }
                v.field_visible = true;
                field.set_placeholder("Message Claude");
                field.set_prompt(&s.draft);
                // Working with nothing typed: the button stops Claude instead.
                let r = v.send_rect();
                if s.draft.trim().is_empty() && s.busy() && !s.stopping && s.status != "Compacting" {
                    button(Action::Stop, r, None, 1, keep(Action::Stop), &mut new_buttons)?;
                } else {
                    button(Action::Send, r, None, if s.draft.trim().is_empty() { 1 } else { 2 }, keep(Action::Send), &mut new_buttons)?;
                }
            }
            Some(q) => {
                let label = fonts.btn.layout(dw, "Answer in chat")?;
                let w = label.width + 24.;
                button(Action::Reply(0), Rect::new(W - EDGE - w, HEAD_Y + 1., w, 28.), Some("Answer in chat"), 0, keep(Action::Reply(0)), &mut new_buttons)?;
                let behind = self.items.iter().map(|s| s.queue.len()).sum::<usize>() - 1;
                if behind > 0 {
                    let t = fonts.body.layout(dw, &format!("{behind} more waiting"))?;
                    let x = W - EDGE - w - 10. - t.width;
                    v.more = Some((t, x));
                }
                if let Some(question) = question {
                    // Three lines of the question beside Clawd, its options below them both, as wide as the panel. Scrolling
                    // reads on through the question first, then the options (Claude gives four at most, which fit). A line
                    // ending in "…" has more below.
                    let text = wrap(dw, &fonts.state, question["question"].as_str().unwrap_or_default(), COL_W)?;
                    let more = text.len().saturating_sub(3);
                    let read = self.scroll.min(more);
                    // Over it, small: which of several questions this is, and whether it takes more than one answer.
                    let one = question["multiSelect"] != true;
                    let count = q.input["questions"].as_array().map_or(1, Vec::len);
                    let mut note = if count > 1 { format!("{} of {count}", q.index + 1) } else { String::new() };
                    if !one {
                        note += if note.is_empty() { "Pick any that apply" } else { " · Pick any that apply" };
                    }
                    let mut y = TOP + (ASK_H - 17. * text.len().min(3) as f32) / 2.;
                    if !note.is_empty() {
                        y -= 7.;
                        line(&note, &fonts.desc, COL_X, y, gfx::T3, COL_W)?;
                        y += 14.;
                    }
                    for (k, t) in text.iter().skip(read).take(3).enumerate() {
                        let last = k == 2 && read < more;
                        line(&if last { format!("{t} …") } else { t.clone() }, &fonts.state, COL_X, y, gfx::T1, COL_W)?;
                        y += 17.;
                    }
                    let (all, wide) = (options(question), W - 2. * EDGE);
                    let mut about = Vec::with_capacity(all.len());
                    for o in all {
                        let d = o["description"].as_str().unwrap_or_default().trim();
                        about.push(if d.is_empty() { vec![] } else { wrap(dw, &fonts.desc, d, wide - 44.)? });
                    }
                    // Two lines of what each means, or one where they would not all fit.
                    let height = |lines: usize| if lines == 0 { 30. } else { 24. + DESC_H * lines as f32 };
                    let total = |lines: usize| all.len() as f32 * (height(lines) + 4.) - 4.;
                    let most = about.iter().map(Vec::len).max().unwrap_or(0).min(2);
                    let lines = if total(most) <= OPTIONS_H { most } else { most.min(1) };
                    let h = height(lines);
                    let fit = (((OPTIONS_H + 4.) / (h + 4.)) as usize).min(all.len());
                    self.scroll = self.scroll.min(more + all.len() - fit);
                    let top = TOP + ASK_H + 6.;
                    for (k, (j, o)) in all.iter().enumerate().skip(self.scroll - read).take(fit).enumerate() {
                        let label = o["label"].as_str().unwrap_or_default();
                        let title = fonts.btn.layout(dw, label)?;
                        panel::trim(&title, wide - 44., fonts.ellipsis.as_ref());
                        let mut sub = vec![];
                        for (n, t) in about[j].iter().take(lines).enumerate() {
                            let cut = n + 1 == lines && about[j].len() > lines;
                            let t = fonts.desc.layout(dw, &if cut { format!("{t} …") } else { t.clone() })?;
                            panel::trim(&t, wide - 44., fonts.ellipsis.as_ref());
                            sub.push(t);
                        }
                        let chosen = q.chosen.iter().any(|c| c == label);
                        new_rows.push(Row { r: Rect::new(EDGE, top + k as f32 * (h + 4.), wide, h), a: Action::Option(j), k, title, sub, one, chosen, key: keep(Action::Option(j)) });
                    }
                    stage_h = ASK_H;
                    v.bottom = top + fit as f32 * (h + 4.) + 4.;
                    v.field_visible = true;
                    field.set_placeholder("Something else…");
                    field.set_prompt(&q.answer);
                    let ready = !q.chosen.is_empty() || !q.answer.trim().is_empty();
                    button(Action::Reply(2), v.send_rect(), None, if ready { 2 } else { 1 }, keep(Action::Reply(2)), &mut new_buttons)?;
                } else {
                    let (title, detail) = ask(q);
                    line(&title, &fonts.name, COL_X, TOP + 2., gfx::T1, COL_W)?;
                    // Claude's own word on what a command is for, after the project.
                    let about = q.input["description"].as_str().filter(|d| matches!(q.tool.as_str(), "Bash" | "PowerShell") && !d.trim().is_empty());
                    let about = about.map_or_else(|| s.project().to_owned(), |d| format!("{} · {d}", s.project()));
                    line(&about, &fonts.body, COL_X, TOP + 28., gfx::T3, COL_W)?;
                    // A plan reads as text, across the panel under them both; a command or change as code, in the column.
                    let plan = q.plan();
                    let (x, y, w, font, most) = if plan {
                        (EDGE, TOP + ASK_H + 6., W - 2. * EDGE, &fonts.body, PLAN_LINES)
                    } else {
                        (COL_X, TOP + 50., COL_W, &fonts.code, CODE_LINES)
                    };
                    let text = page(dw, font, &detail, w - 20., most, &mut self.scroll)?;
                    let inset = Rect::new(x, y, w, 12. + 15. * text.len().max(1) as f32);
                    for (k, t) in text.iter().enumerate() {
                        line(t, font, x + 10., y + 6. + 15. * k as f32, gfx::T2, w - 20.)?;
                    }
                    v.inset = Some(inset);
                    let by = if plan { inset.y + inset.h + 8. } else { TOP + stage_h.max(inset.y + inset.h + 8. + 28. - TOP) - 28. };
                    stage_h = if plan { ASK_H } else { by + 28. - TOP };
                    let (yes, no) = if plan { ("Approve", "Keep planning") } else { ("Allow once", "Deny") };
                    let nw = if plan { 112. } else { 76. };
                    button(Action::Reply(1), Rect::new(W - EDGE - 104., by, 104., 28.), Some(yes), 2, keep(Action::Reply(1)), &mut new_buttons)?;
                    button(Action::Reply(-1), Rect::new(W - EDGE - 104. - 8. - nw, by, nw, 28.), Some(no), 1, keep(Action::Reply(-1)), &mut new_buttons)?;
                    v.bottom = by + 28.;
                    // Not to be asked again: only where all it would allow can be read on the button.
                    if let Some(text) = always(q)
                        && fonts.btn.layout(dw, &text)?.width <= W - 2. * EDGE - 24.
                    {
                        button(Action::Reply(3), Rect::new(EDGE, v.bottom + 8., W - 2. * EDGE, 28.), Some(&text), 1, keep(Action::Reply(3)), &mut new_buttons)?;
                        v.bottom += 36.;
                    }
                    // No, and why: Claude reads it and goes on from there.
                    v.bottom += 8.;
                    v.field_visible = true;
                    field.set_placeholder(if plan { "Or say what to change" } else { "Or say what to do instead" });
                    field.set_prompt(&q.answer);
                    button(Action::Reply(2), v.send_rect(), None, if q.answer.trim().is_empty() { 1 } else { 2 }, keep(Action::Reply(2)), &mut new_buttons)?;
                }
            }
        }
        // How full the session's context is, in the header of the session view (≈: estimated from its transcript).
        v.meters.clear();

        if current.is_some() || v.page {
            v.was.clear();
            v.unsaid = false;
        }
        if current.is_none()
            && !v.page
            && let Some((c, estimated)) = s.context
        {
            let mark = if estimated { "\u{2248}" } else { "" };
            let color = if c >= 95. { pet::RED } else if c >= 80. { pet::AMBER } else { 0xe58a6b };
            let label = fonts.body.layout(dw, &format!("{mark}{c:.0}% context"))?;
            let x = W - EDGE - label.width - 16.;
            v.meters.push(Meter { x, color, label, arc: ring(&g.factory, (c / 100.).clamp(0., 1.) as f32)? });
        }
        // The model and effort at work, centred under him (a question's options take that room).
        let engine = s.engine();
        v.engine = None;
        if !engine.is_empty() && question.is_none() && !current.is_some_and(Request::plan) {
            let t = fonts.tag.layout(dw, &engine)?;
            let width = t.width.min(STAGE_W);
            panel::trim(&t, width, fonts.ellipsis.as_ref());
            v.engine = Some((t, EDGE + (STAGE_W - width) / 2.));
        }
        v.waiting = current.is_none() && !s.busy() && s.hold.is_none();
        v.stage_h = stage_h;
        v.rows = new_rows;
        v.buttons = new_buttons;
        v.pointer(self.hover, self.pressed.map(|p| p.0), now);
        Ok(())
    }
    /// `h`: the panel's height on screen now, less than its content while the glass still grows.
    pub(crate) fn paint(&self, p: &Painter, h: f32, now: f64, blink: f64) {
        let v = &self.scene;
        let (ho, so, co, fo) = (v.head.0.get(now), v.stage.0.get(now) * (1. - v.away.get(now)), v.col.0.get(now), v.foot.0.get(now));
        if ho <= 0. && so <= 0. && co <= 0. && fo <= 0. {
            return;
        }
        // Nothing shows before the glass has reached its foot, and nothing is ever drawn past the glass.
        let reach = |bottom: f32| ((h - bottom) / (0.5 * panel::BOTTOM)).clamp(0., 1.);
        p.with(gfx::translate(0., 0.));
        p.push_clip(Rect::new(-EDGE, -EDGE, W + 2. * EDGE, h + EDGE + super::super::island::CHROME_BAND / super::super::island::ZOOM), D2D1_ANTIALIAS_MODE_ALIASED);
        // The header's right end changes with the column.
        let ro = ho.min(co);
        let stage = v.stage_rect();
        let head = panel::part_matrix(&v.head, panel::head_box(W), now);
        let stage_m = panel::part_matrix(&v.stage, stage, now);
        let col = panel::part_matrix(&v.col, Rect::new(COL_X, TOP, COL_W, stage.h), now);
        // The reply opening or folding: the message box travels with the glass's edge, the reply's box between them.
        let dy = if now - v.slid < SLIDE_MS && v.swap.is_none() { h - panel::BOTTOM - 28. - v.bottom } else { 0. };
        let foot = gfx::mul(gfx::translate(0., dy), panel::part_matrix(&v.foot, Rect::new(EDGE, v.bottom, W - 2. * EDGE, 28.), now));
        panel::paint_back(p, &v.back, panel::back_rect(), head, ho, now);
        p.with(head);
        if let (Some(t), Some(r)) = (&v.title, v.title_rect()) {
            // As the media title: lifts a device pixel, presses, and underlines on hover.
            let (hover, k) = (v.title_key.hover(now).clamp(0., 1.), v.title_key.scale(now));
            let tm = gfx::mul(gfx::mul(gfx::scale_at(k, k, r.x + r.w / 2., r.y + r.h / 2.), gfx::translate(0., -hover.round() * gfx::foreground_pixel())), head);
            p.with(tm);
            p.set(if v.title_alert {
                // Claude orange, softly breathing (full to 45 % and back, 1.8 s), so the way to the app is plain to see.
                let k = 0.5 + 0.5 * (((now - v.opened) / 1800. * std::f64::consts::TAU).cos() as f32);
                panel::mix(ACCENT, ho * (0.45 + 0.55 * k))
            } else {
                rgb(gfx::T2, ho)
            });
            t.draw(p.dc, p.brush, r.x, HEAD_Y + 6.5);
            if hover > 0. {
                p.with(tm);
                panel::link_underline(p.dc, &v.underline, r.x, v.title_under, r.w, 0.75 * gfx::foreground_pixel(), hover * ho);
            }
        }
        for m in &v.meters {
            let (cx, cy) = (m.x + 5.5, HEAD_Y + 15.);
            p.with(head);
            p.set(panel::white(0.14 * ro));
            unsafe { p.dc.DrawEllipse(&D2D1_ELLIPSE { point: gfx::d2d(gfx::Pt { x: cx, y: cy }), radiusX: 5., radiusY: 5. }, p.brush, 2., None) };
            if let Some(arc) = &m.arc {
                p.with(gfx::mul(gfx::translate(cx, cy), head));
                p.set(rgb(m.color, ro));
                unsafe { p.dc.DrawGeometry(arc, p.brush, 2., p.round) };
            }
            p.with(head);
            p.set(rgb(gfx::T2, ro));
            m.label.draw(p.dc, p.brush, m.x + 16., HEAD_Y + 7.5);
        }
        if let Some((t, x)) = &v.more {
            p.with(head);
            p.set(rgb(gfx::T2, ro));
            t.draw(p.dc, p.brush, *x, HEAD_Y + 7.5);
        }
        // Clawd standing free beside his session.
        p.with(stage_m);
        // Arriving: a small arc up and down as his spot fades in (the entrance keeps frames coming meanwhile).
        let t = now - v.opened - 170.;
        let hop = if (0. ..360.).contains(&t) { (t / 360. * std::f64::consts::PI).sin() as f32 * 3. * hero() } else { 0. };
        let ground = v.ground.get(now);
        pet::draw(p.dc, p.brush, v.pose.0, v.frame, stage.x + stage.w / 2., ground - hop, hero(), 0., so, true);
        if let Some((t, x)) = &v.engine {
            p.with(stage_m);
            p.set(rgb(gfx::T3, so.min(co) * v.pet_key.hover(now) * reach(ground + TAG_H)));
            t.draw(p.dc, p.brush, *x, ground + TAG_H - 12.);
        }
        p.with(col);
        if let Some(mut inset) = v.inset {
            // Nothing of it before the message box has made way.
            inset.h = (inset.h + dy).max(0.);
            let op = co * reach(inset.y + inset.h) * (inset.h / 16.).min(1.);
            let (foldable, flash) = (v.foldable, if v.foldable { v.flash.get(now) } else { 0. });
            let m = if foldable { panel::row_matrix(inset, 1. - (1. - v.reply_key.scale(now)) * 0.375, 1., col) } else { col };
            p.with(m);
            // Only a command, change or plan has a box; the reply and the agents are plain text.
            if v.reply.is_empty() {
                p.smooth(inset, 8_f32.min(inset.h / 2.), gfx::color(0., 0., 0., 0.32 * op));
            }
            if flash > 0. {
                p.smooth(inset, 8., panel::mix(ACCENT, 0.16 * flash * op));
            }
            for (k, t) in v.reply.iter().enumerate() {
                // Each line comes and goes as the box's edge passes it.
                let y = inset.y + 6. + 15. * k as f32;
                let a = co * reach(y + 16.) * ((inset.y + inset.h - y - 14.) / 6.).clamp(0., 1.);
                if a > 0. {
                    p.with(m);
                    p.set(rgb(gfx::T2, a));
                    t.draw(p.dc, p.brush, inset.x + 12., y);
                }
            }
            if foldable && let Some(icons) = &v.icons {
                let hover = v.reply_key.hover(now);
                p.with(m);
                p.smooth(inset, 8., panel::white(0.04 * hover * op));
                // The arrow turns over with the box.
                let open = ((inset.h - 27.) / (15. * (v.reply.len() - 1) as f32)).clamp(0., 1.);
                let (x, y) = (inset.x + inset.w - 22., inset.y + 7.5);
                p.icon(&icons.more, x, y, 12., gfx::mul(gfx::scale_at(1., 1. - 2. * open, x + 6., y + 6.), m), rgb(if hover > 0.5 { gfx::T1 } else { gfx::T2 }, op), false);
            }
        }
        // The old words go, then the new come: never one over the other.
        let fade = v.fade.get(now).clamp(0., 1.);
        let (new, old) = (((fade - 0.4) / 0.6).clamp(0., 1.), (1. - fade / 0.4).clamp(0., 1.));
        for (a, (t, x, y, c)) in v.lines.iter().map(|l| (1., l)).chain(v.saying.iter().map(|l| (new, l))).chain(v.was.iter().filter(|_| old > 0.).map(|l| (old, l))) {
            p.with(col);
            p.set(rgb(*c, a * co * reach(*y + 16.)));
            t.draw(p.dc, p.brush, *x, *y);
        }
        // What stands over the message box shows once that has made way for it.
        let clear = |r: Rect| if v.field_visible { ((v.bottom + dy - r.y - r.h - 2.) / 6.).clamp(0., 1.) } else { 1. };
        for r in &v.rows {
            let enter = v.enter[r.k.min(3)].get(now);
            let op = co * enter.clamp(0., 1.) * reach(r.r.y + r.r.h) * clear(r.r);
            let m = panel::row_matrix(r.r, 1. - (1. - r.key.scale(now)) * 0.375, enter, col);
            p.with(m);
            let quiet = matches!(r.a, Action::Select(_));
            let fill = if r.chosen { panel::mix(ACCENT, op * 0.2) } else if quiet { panel::white(0.06 * r.key.hover(now) * op) } else { panel::row_fill(r.key.hover(now), op) };
            p.smooth(r.r, (r.r.h / 2.).min(15.), fill);
            let ink = if r.chosen { panel::mix(ACCENT, op) } else { rgb(gfx::T1, op) };
            match &v.icons {
                // An option: its tick box, then its label.
                Some(icons) if matches!(r.a, Action::Option(_)) => {
                    let b = Rect::new(r.r.x + 8., r.r.y + (r.r.h - 16.) / 2., 16., 16.);
                    p.rounded(b, if r.one { 8. } else { 5. }, panel::white(0.08 * op), panel::white(0.));
                    if r.chosen && r.one {
                        p.rounded(b.inflate(-4.5), 3.5, ink, panel::white(0.));
                    } else if r.chosen {
                        p.icon(&icons.check, b.x + 2., b.y + 2., 12., m, ink, false);
                    }
                    p.with(m);
                    p.set(ink);
                    let y = r.r.y + (r.r.h - 16. - DESC_H * r.sub.len() as f32) / 2.;
                    r.title.draw(p.dc, p.brush, r.r.x + 32., y);
                    p.set(rgb(gfx::T3, op));
                    for (n, sub) in r.sub.iter().enumerate() {
                        sub.draw(p.dc, p.brush, r.r.x + 32., y + 16. + DESC_H * n as f32);
                    }
                }
                Some(icons) if r.a == Action::Edit => {
                    p.with(m);
                    p.set(rgb(gfx::T2, op));
                    r.title.draw(p.dc, p.brush, r.r.x + 12., r.r.y + 6.);
                    v.unqueue.paint(p, bin(r.r), m, op, &icons.bin, None, now);
                }
                // A changed file; or another session (`quiet`): its dot, its name, its state.
                _ => {
                    if quiet {
                        let dot = self.items.iter().find(|s| matches!(r.a, Action::Select(j) if self.items.get(j).is_some_and(|x| x.id == s.id))).map_or(0, |s| describe(s).1);
                        p.rounded(Rect::new(r.r.x + 12., r.r.y + 11., 6., 6.), 3., if dot == 0 { panel::white(0.3 * op) } else { rgb(dot, op) }, panel::white(0.));
                    }
                    p.with(m);
                    p.set(if quiet && r.key.hover(now) <= 0.5 { rgb(gfx::T2, op) } else { ink });
                    r.title.draw(p.dc, p.brush, r.r.x + if quiet { 24. } else { 12. }, r.r.y + 6.);
                    p.set(rgb(gfx::T3, op));
                    r.sub[0].draw(p.dc, p.brush, r.r.x + r.r.w - 12. - r.sub[0].width.min(r.r.w * 0.4 - 32.), r.r.y + 7.5);
                }
            }
        }
        if v.field_visible
            && let (Some(field), Some(icons)) = (&v.field, &v.icons)
        {
            field.paint(p, v.field_rect(), foot, fo * reach(v.bottom + 28. + dy), ACCENT, &icons.chat, 28., now, blink)
        }
        for b in &v.buttons {
            let (m, op) = if b.r.y < TOP { (head, ro) } else if b.r.y >= v.bottom && v.field_visible { (foot, fo) } else { (col, co) };
            let below = b.r.y >= v.bottom;
            let op = op * reach(b.r.y + b.r.h + if below { dy } else { 0. }) * if below || b.r.y < TOP { 1. } else { clear(b.r) };
            let hover = b.key.hover(now);
            if b.tone == 3 {
                // A line of text: a faint box only when pointed at.
                if let (Some(label), Some(icons)) = (&b.label, &v.icons) {
                    let m = panel::row_matrix(b.r, b.key.scale(now), 1., m);
                    // Amber while one of the other sessions needs the user.
                    let asks = b.a == Action::Others && self.items.iter().any(|s| s.priority() == 5 && self.selected.as_ref() != Some(&s.id));
                    let ink = rgb(if asks { pet::AMBER } else if hover > 0.5 { gfx::T1 } else { gfx::T2 }, op);
                    p.with(m);
                    p.smooth(b.r, 10., panel::white(0.06 * hover * op));
                    p.set(ink);
                    label.draw(p.dc, p.brush, b.r.x + 8., b.r.y + 2.5);
                    p.icon(&icons.next, b.r.x + b.r.w - 17., b.r.y + 5., 10., m, ink, false);
                }
                continue;
            }
            let fill = match b.tone {
                2 => panel::mix(ACCENT, op * (0.22 + 0.08 * hover)),
                1 => panel::white((super::super::card::FILL_REST + 0.04 * hover) * op),
                _ => panel::white(0.04 * hover * op),
            };
            let mat = b.key.paint(p, b.r, m, op, fill, now);
            let ink = match b.tone {
                2 => panel::mix(ACCENT, op),
                1 => rgb(gfx::T1, op),
                _ => rgb(gfx::T2, op),
            };
            match (&b.label, &v.icons) {
                (Some(label), _) => {
                    p.with(mat);
                    p.set(ink);
                    label.draw(p.dc, p.brush, b.r.x + (b.r.w - label.width) / 2., b.r.y + (b.r.h - 16.) / 2.);
                }
                (None, Some(icons)) => {
                    let icon = match b.a {
                        Action::Stop => &icons.stop,
                        Action::Copy if v.flash.get(now) > 0.5 => &icons.check,
                        Action::Copy => &icons.copy,
                        // An answer always goes to Claude itself.
                        Action::Send if v.waiting => &icons.out,
                        _ => &icons.send,
                    };
                    let size = if b.a == Action::Copy { 12. } else { 14. };
                    p.icon(icon, b.r.x + (b.r.w - size) / 2., b.r.y + (b.r.h - size) / 2., size, mat, ink, b.a == Action::Stop);
                }
                _ => {}
            }
        }
        p.with(gfx::translate(0., 0.));
        p.pop_clip();
        p.reset();
    }
    pub(crate) fn focused(&self) -> bool {
        self.scene.field.as_ref().is_some_and(|f| f.focused && f.window_focused)
    }
    pub(crate) fn blur(&mut self, now: f64) {
        self.scene.blur(now);
        self.high = 0;
    }
    /// Focus may reach the island after the click that asked for it.
    pub(crate) fn window_focus(&mut self, on: bool, now: f64) {
        if let Some(f) = &mut self.scene.field {
            f.window_focused = on;
            f.epoch = now;
        }
    }
    pub(in crate::native) fn input(&mut self, input: Input, x: f32, y: f32, now: f64) {
        let hit = self.scene.hit(x, y);
        match input {
            Input::Move(..) => {
                self.hover = hit;
                hand(match hit {
                    Some(Action::Field) => 2,
                    Some(_) => 1,
                    None => 0,
                })
            }
            Input::Down(..) => {
                self.hover = hit;
                self.pressed = hit.map(|a| (a, self.ticket()));
                if hit == Some(Action::Field) {
                    let r = self.scene.field_rect();
                    if !self.owner.0.is_null() {
                        self.take_keyboard()
                    }
                    if let Some(f) = self.scene.field.as_mut() {
                        f.window_focused = self.owner.0.is_null() || unsafe { GetFocus() == self.owner };
                        f.focus(now);
                        f.click(x, r);
                    }
                }
            }
            Input::Up(..) => {
                if let Some((a, t)) = self.pressed.take()
                    && hit == Some(a)
                    && t == self.ticket()
                    && a != Action::Field
                {
                    if a == Action::Pet && !matches!(self.scene.pose.0, "Question" | "Permission") {
                        self.scene.pose = ("Hello", now);
                    }
                    match a {
                        // Back in the box, ready to be changed.
                        Action::Edit => self.summon = Some(now),
                        Action::Copy => {
                            let text = self.index().map(|i| self.items[i].reply.as_str());
                            if crate::clipboard::win::write_entry(crate::clipboard::Kind::Text, text, None, None, None).is_ok() {
                                panel::copied(&mut self.scene.flash, now);
                            }
                        }
                        _ => {}
                    }
                    self.act(a);
                    // The one answer a question takes goes as soon as it has been seen lit.
                    if let Action::Option(_) = a
                        && let Some(q) = self.index().and_then(|i| self.items[i].queue.first())
                        && q.question().is_some_and(|q| q["multiSelect"] != true)
                    {
                        self.sending = Some((now + SEND_MS, t, q.index));
                    }
                }
            }
            Input::Leave | Input::Cancel => {
                self.hover = None;
                self.pressed = None;
                hand(0)
            }
            Input::Wheel(delta, ..) => {
                let over = self.scene.inset.is_some_and(|r| r.contains(x, y)) || matches!(hit, Some(Action::File(_) | Action::Select(_)));
                let reading = (self.unfolded || self.listing.is_some()) && over;
                if self.ticket() != 0 || reading {
                    self.scroll = if delta < 0 { self.scroll + 1 } else { self.scroll.saturating_sub(1) };
                    self.dirty = true
                }
            }
            Input::Key(27, _) => self.act(Action::Close),
            Input::Key(vk @ (38 | 40), _) if self.ticket() == 0 && !self.items.is_empty() => {
                if let Some(i) = self.index() {
                    let n = self.items.len();
                    self.act(Action::Select((i + if vk == 38 { n - 1 } else { 1 }) % n))
                }
            }
            Input::Key(13, _) if self.focused() && unsafe { GetKeyState(16) } >= 0 => self.act(if self.ticket() != 0 { Action::Reply(2) } else { Action::Send }),
            Input::Key(..) | Input::Char(_) if self.focused() && self.scene.field_visible => {
                let Some(i) = self.index() else { return };
                let Some(f) = self.scene.field.as_mut() else { return };
                let changed = match input {
                    Input::Key(86, true) => super::super::clipboard_text().is_some_and(|v| f.paste_prompt(&v, now)),
                    Input::Key(13, _) => f.paste_prompt("\n", now),
                    Input::Key(vk, ctrl) => {
                        f.epoch = now;
                        f.key(vk, ctrl)
                    }
                    Input::Char(unit) if unit >= 32 => {
                        if (0xd800..=0xdbff).contains(&unit) {
                            self.high = unit;
                            return;
                        }
                        let ch = if self.high != 0 {
                            char::decode_utf16([std::mem::take(&mut self.high), unit]).next().and_then(|c| c.ok())
                        } else {
                            char::from_u32(unit as u32)
                        };
                        ch.is_some_and(|c| f.type_char(c, now))
                    }
                    _ => false,
                };
                if changed && let Some(draft) = self.items[i].input() {
                    draft.clone_from(&f.query);
                    self.dirty = true
                }
            }
            _ => {}
        }
        self.scene.pointer(self.hover, self.pressed.map(|p| p.0), now);
    }
    pub(super) fn act(&mut self, a: Action) {
        self.dirty = true;
        let Some(i) = self.index() else { return };
        let (len, paged) = (self.items.len(), self.paged());
        let s = &mut self.items[i];
        match a {
            // One level up: from a page to the session, an opened reply folded, then home.
            Action::Close if paged => (self.listing, self.scroll) = (None, 0),
            Action::Close if self.unfolded => (self.unfolded, self.scroll) = (false, 0),
            Action::Close => self.close(),
            Action::Reveal => {
                bridge::reveal(s.window, s.pid);
            }
            Action::Select(j) if j < len => {
                self.pick(j);
                self.chosen.clone_from(&self.selected)
            }
            Action::Send => self.submit_prompt(),
            Action::Edit => {
                let out = std::mem::take(&mut s.outbox);
                s.give_back(out);
            }
            Action::Unqueue => s.outbox.clear(),
            Action::Files | Action::Others => (self.listing, self.unfolded, self.scroll) = (Some(a), false, 0),
            Action::File(n) => {
                if let Some(f) = s.files.get(n) {
                    crate::search::win::open::reveal(f.into());
                }
            }
            Action::Unfold => (self.unfolded, self.scroll) = (!self.unfolded, 0),
            Action::Stop if s.busy() && s.status != "Compacting" => {
                bridge::stop(&s.id);
                s.stopping = true;
                // A tool already running finishes first: no hook can cut it short.
                s.notice = if s.calls.is_empty() { String::new() } else { "After this step".into() };
            }
            Action::Option(n) => {
                let Some(q) = s.queue.first_mut() else { return };
                let Some(question) = q.question() else { return };
                let Some(label) = options(question).get(n).and_then(|v| v["label"].as_str()).map(str::to_owned) else { return };
                if question["multiSelect"] != true {
                    q.chosen.clear();
                    q.answer.clear()
                }
                if let Some(k) = q.chosen.iter().position(|v| v == &label) {
                    q.chosen.remove(k);
                } else {
                    q.chosen.push(label)
                }
            }
            Action::Reply(code) => {
                let Some(q) = s.queue.first_mut() else { return };
                let answer = match code {
                    2 if q.question().is_none() => {
                        if q.answer.trim().is_empty() {
                            return;
                        }
                        q.decide(-1)
                    }
                    2 => {
                        self.scroll = 0;
                        let Some(answer) = q.submit() else { return };
                        answer
                    }
                    0 => Value::Null,
                    _ if q.question().is_none() => q.decide(code),
                    _ => return,
                };
                let q = s.queue.remove(0);
                if let Some(t) = q.token {
                    let _ = t.reply.send(answer);
                }
                // Typed, then allowed or left to the chat: the words are not lost.
                if matches!(code, 0 | 1 | 3) {
                    s.give_back(q.answer);
                }
                self.reset();
            }
            _ => {}
        }
    }
}
/// A usage ring's arc, clockwise from the top, `frac` of the way round (radius 5, about its centre).
fn ring(factory: &windows::Win32::Graphics::Direct2D::ID2D1Factory1, frac: f32) -> Result<Option<ID2D1PathGeometry1>> {
    if frac < 0.01 {
        return Ok(None);
    }
    let a = frac.min(0.999) * std::f32::consts::TAU;
    let (x, y) = (5. * a.sin(), -5. * a.cos());
    gfx::svg_path(factory, &format!("M0 -5A5 5 0 {} 1 {x:.3} {y:.3}", u8::from(frac > 0.5))).map(Some)
}
