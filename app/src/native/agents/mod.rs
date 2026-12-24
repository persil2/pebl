//! Claude Code beside the clock. The island thread owns every session, draft and native view.
use super::{
    Event as Ui,
    gfx::{self, Font, Gfx, Rect},
};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{Arc, mpsc::Sender},
    time::{Duration, Instant},
};
use windows::Win32::Foundation::*;
mod bridge;
mod pet;
pub(crate) mod setup;
#[cfg(test)]
mod tests;
mod view;
pub use bridge::{hook, status};
pub(super) use view::W as PANEL_W;
use view::{Action, Scene};
type Sink = Arc<dyn Fn(Event) + Send + Sync>;
pub struct Pending {
    id: u64,
    reply: Sender<Value>,
}
pub enum Event {
    Signal(Value, Option<Pending>),
    Expire(u64),
    Gone(u32),
    /// A message that never reached its session (its id, the text).
    Lost(String, String),
}
#[derive(Default)]
struct Request {
    token: Option<Pending>,
    /// The tool call it asks about (its PreToolUse's id): once that call ends, it was answered elsewhere.
    call: String,
    tool: String,
    input: Value,
    answer: String,
    answers: Value,
    index: usize,
    chosen: Vec<String>,
    /// The rules Claude Code offers to save, so it need not ask again.
    rules: Value,
}
impl Request {
    fn plan(&self) -> bool {
        self.tool == "ExitPlanMode"
    }
    /// The answer to 1 allow, 3 allow and save its rules, else deny. (Tested 2026-12-22: a plan denied with a reason stays
    /// in plan mode; the rules sent back are saved as Claude Code's own dialog saves them.)
    fn decide(&self, code: i8) -> Value {
        let mut v = bridge::decision(code > 0);
        let d = &mut v["hookSpecificOutput"]["decision"];
        if code == 3 {
            d["updatedPermissions"] = self.rules.clone();
        } else if self.plan() && code > 0 {
            d["updatedInput"] = self.input.clone();
        } else if code < 0 {
            let said = self.answer.trim();
            let no = if self.plan() { "The user wants to keep planning" } else { "The user said no" };
            if !said.is_empty() {
                d["message"] = json!(format!("{no}, and wrote:\n\n{said}"));
            } else if self.plan() {
                d["message"] = json!(format!("{no}. Ask what they would like changed, and wait for their answer."));
            }
        }
        v
    }
    fn question(&self) -> Option<&Value> {
        if self.tool != "AskUserQuestion" {
            return None;
        }
        self.input["questions"].as_array()?.get(self.index)
    }
    fn submit(&mut self) -> Option<Value> {
        let q = self.question()?.clone();
        let mut values = self.chosen.clone();
        if !self.answer.trim().is_empty() {
            values.push(self.answer.clone())
        }
        if values.is_empty() {
            return None;
        }
        self.answers[q["question"].as_str()?] = json!(values.join(", "));
        self.index += 1;
        self.answer.clear();
        self.chosen.clear();
        if self.question().is_some() {
            return None;
        }
        let mut input = self.input.clone();
        input["answers"] = self.answers.clone();
        Some(json!({"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"allow","updatedInput":input}}}))
    }
}
/// A tool call under way: what it is at, and the agent making it ("": Claude itself).
struct Call {
    tool: String,
    id: String,
    at: Instant,
    about: String,
    agent: String,
}
/// An agent at work: its id, the call that sent it, and what it was sent to do.
struct Agent {
    id: String,
    call: String,
    name: String,
}
struct Session {
    pid: Option<u32>,
    /// Its terminal window, as its hooks found it (None in the Claude app).
    window: Option<isize>,
    id: String,
    cwd: String,
    status: &'static str,
    at: Instant,
    draft: String,
    /// Typed while Claude worked: handed over in the same session when it stops.
    outbox: String,
    /// Idle: its waiter (background Stop hook), which hands it pebl's next message.
    hold: Option<Pending>,
    /// Tool calls under way, to pair a permission request with its call and to see one wait on the user.
    calls: Vec<Call>,
    agents: Vec<Agent>,
    /// The files changed this turn.
    files: Vec<String>,
    /// How full its context window is (percent; true: estimated from its transcript), the window's size if a status
    /// line said, and when a status line last reported it.
    context: Option<(f64, bool)>,
    context_size: Option<u64>,
    context_exact: Option<Instant>,
    /// Its model (id) and effort level ("" unknown, or a model without one), and whether its status line told them: that
    /// is the session's own setting, where a hook may carry the level of a skill at work.
    model: String,
    effort: String,
    from_line: bool,
    /// The tool Claude last reached for, and what it is at ("island.rs", "Build the release exe").
    tool: String,
    about: String,
    /// When this turn began, how long the last one took, and the reply it ended with (memory only).
    turn: Option<Instant>,
    took: Option<Duration>,
    reply: String,
    /// Compacting in the middle of a turn: Claude carries on after it.
    mid_turn: bool,
    /// Why its last turn failed: "limit", "overloaded", "auth", "billing", or "" (unknown).
    failure: String,
    /// Stopped from pebl: shown stopped at once, while Claude takes its next step's refusal and wraps up.
    stopping: bool,
    /// Waiting on a prompt only Claude Code itself shows (one no hook can answer, like an app's own approval): pebl
    /// says so until the session moves on.
    in_app: bool,
    queue: Vec<Request>,
    notice: String,
}
impl Session {
    fn new(id: String, cwd: String) -> Self {
        Self {
            pid: None,
            window: None,
            id,
            cwd,
            status: "Idle",
            at: Instant::now(),
            draft: String::new(),
            outbox: String::new(),
            hold: None,
            calls: vec![],
            agents: vec![],
            files: vec![],
            context: None,
            context_size: None,
            context_exact: None,
            model: String::new(),
            effort: String::new(),
            from_line: false,
            tool: String::new(),
            about: String::new(),
            turn: None,
            took: None,
            reply: String::new(),
            mid_turn: false,
            failure: String::new(),
            stopping: false,
            in_app: false,
            queue: vec![],
            notice: String::new(),
        }
    }
    /// A message that could not be handed over is in the box again, ahead of anything typed since.
    fn give_back(&mut self, text: String) {
        if !text.is_empty() {
            self.draft = if self.draft.is_empty() { text } else { format!("{text}\n\n{}", self.draft) };
        }
    }
    /// A turn begins.
    fn begin(&mut self) {
        self.turn = Some(Instant::now());
        self.took = None;
        self.reply.clear();
        self.files.clear();
        self.tool.clear();
    }
    /// Compacted between turns: idle again. A message typed meanwhile goes to its waiter, or back in the box.
    fn settle(&mut self) {
        self.status = "Idle";
        let out = std::mem::take(&mut self.outbox);
        if out.is_empty() {
            return;
        }
        self.notice.clear();
        if self.hold.take().is_some_and(|h| h.reply.send(json!(note(&out))).is_ok()) {
            self.status = "Thinking";
            self.begin();
        } else {
            self.give_back(out);
        }
    }
    /// The last reply is on show: nothing at work, nothing asked.
    fn replied(&self) -> bool {
        !self.reply.is_empty() && !self.busy() && self.queue.is_empty()
    }
    fn project(&self) -> &str {
        Path::new(&self.cwd).file_name().and_then(|s| s.to_str()).unwrap_or("Session")
    }
    /// Waiting on a prompt only the app shows: Claude Code said so, or a tool that asks the user (screen access, a
    /// session card, a terminal approval) has run past `ASKING_MS`, longer than any of them takes unanswered.
    fn waiting_in_app(&self) -> bool {
        self.in_app || self.asking().is_some_and(|left| left <= 0.)
    }
    /// Milliseconds until the longest-running asking tool call counts as waiting on the user (None: none running).
    fn asking(&self) -> Option<f64> {
        self.calls
            .iter()
            .filter(|c| asks_in_app(&c.tool))
            .map(|c| ASKING_MS - c.at.elapsed().as_secs_f64() * 1000.)
            .reduce(f64::min)
    }
    /// "Opus 5.6 · high", as far as it is known.
    fn engine(&self) -> String {
        match (model_name(&self.model), self.effort.as_str()) {
            (m, "") => m,
            (m, e) if m.is_empty() => format!("{e} effort"),
            (m, e) => format!("{m} · {e}"),
        }
    }
    fn busy(&self) -> bool {
        matches!(self.status, "Thinking" | "Working" | "Searching" | "Tool failed" | "Compacting")
    }
    fn state(&self) -> &'static str {
        if let Some(req) = self.queue.first() {
            if req.question().is_some() { "Question" } else { "Permission" }
        } else if self.waiting_in_app() {
            "Permission"
        } else if self.stopping {
            "Idle"
        } else if self.status == "Done" && self.at.elapsed().as_secs() >= 10 {
            if self.agents.is_empty() { "Idle" } else { "Working" }
        } else if self.status == "Tool failed" && self.at.elapsed().as_secs() >= 3 {
            "Working"
        } else if self.lingers() {
            at_work(&self.tool)
        } else if self.status == "Idle" && !self.agents.is_empty() {
            "Working"
        } else {
            self.status
        }
    }
    /// Between two tool calls: still at the last one, until the pause is long enough to be thinking.
    fn lingers(&self) -> bool {
        self.status == "Thinking" && !self.tool.is_empty() && self.at.elapsed().as_secs_f64() * 1000. < THINK_MS
    }
    /// Clawd's scene: his state, told apart by the tool at work.
    fn pose(&self) -> &'static str {
        match (self.state(), self.tool.as_str()) {
            // Its turn is over; agents it sent off still work.
            ("Working", _) if !self.busy() => "Agents",
            ("Working" | "Searching", "WebFetch" | "WebSearch") => "Web",
            ("Working", "Edit" | "MultiEdit" | "Write" | "NotebookEdit") => "Editing",
            ("Working", "Task" | "Agent") => "Agents",
            (state, _) => state,
        }
    }
    /// His pose, with a coffee now and then through a long turn: after two minutes, then every five.
    fn scene(&self) -> &'static str {
        let pose = self.pose();
        let secs = self.turn.map_or(0, |t| t.elapsed().as_secs());
        let due = secs >= 120 && (secs - 120) % 300 < (pet::COFFEE_MS / 1000.) as u64;
        if due && matches!(pose, "Thinking" | "Working" | "Editing" | "Web" | "Searching" | "Agents") { "Coffee" } else { pose }
    }
    fn priority(&self) -> u8 {
        match self.state() {
            "Question" | "Permission" => 5,
            "Tool failed" | "Error" => 4,
            "Working" | "Searching" | "Compacting" => 3,
            "Thinking" => 2,
            "Done" => 1,
            _ => 0,
        }
    }
    fn input(&mut self) -> Option<&mut String> {
        if let Some(req) = self.queue.first_mut() {
            Some(&mut req.answer)
        } else {
            Some(&mut self.draft)
        }
    }
}
pub struct Companions {
    /// Called up by the shortcut (when): focus goes to his panel once it is open.
    summon: Option<f64>,
    /// Opened by the shortcut (the pointer elsewhere): stays open while it has the keyboard.
    keyboard: bool,
    /// The window that had the keyboard before his box took it: it gets it back when the panel closes.
    back: HWND,
    owner: HWND,
    send: Sink,
    started: bool,
    items: Vec<Session>,
    selected: Option<String>,
    /// The session the user last picked: his panel opens on it again.
    chosen: Option<String>,
    scene: Scene,
    dirty: bool,
    scroll: usize,
    /// The last reply is opened up; each new one starts folded to its first line.
    unfolded: bool,
    /// The page opened: the files changed (`Action::Files`) or the other sessions (`Action::Others`).
    listing: Option<Action>,
    /// The pill's pose (state, since when in ms) and its frame.
    pose: (&'static str, f64),
    /// The last pose shown on the pill: he fades out in it as the pill closes up after the last session.
    last: &'static str,
    step: usize,
    /// Clawd's pixel on the pill at the display's scale.
    unit: f32,
    hover: Option<Action>,
    pressed: Option<(Action, u64)>,
    /// A picked answer about to be sent: when (ms), and the request and question it answers.
    sending: Option<(f64, u64, usize)>,
    high: u16,
}
impl Companions {
    pub(super) fn new(owner: HWND, post: impl Fn(Ui) + Send + Sync + 'static) -> Self {
        let post = Arc::new(post);
        let again = post.clone();
        let mut a = Self::empty(owner, Arc::new(move |v| post(Ui::Agents(v))));
        // Claude Code gets pebl's hooks (again, should pebl have moved) on every start; the first time, once you accept.
        if setup::enabled(setup::CLAUDE) {
            std::thread::spawn(move || {
                // "Not now": off at once, his shortcut too.
                if !setup::connect() {
                    again(Ui::Setting(super::settings::Change::Agents));
                }
            });
        }
        a.refresh();
        a
    }
    pub(crate) fn empty(owner: HWND, send: Sink) -> Self {
        Self {
            owner,
            summon: None,
            keyboard: false,
            back: HWND::default(),
            send,
            started: false,
            items: vec![],
            selected: None,
            chosen: None,
            scene: Scene::default(),
            dirty: true,
            scroll: 0,
            unfolded: false,
            listing: None,
            pose: ("", 0.),
            last: "",
            step: 0,
            unit: 1.6,
            hover: None,
            pressed: None,
            sending: None,
            high: 0,
        }
    }
    pub(super) fn refresh(&mut self) {
        if !setup::enabled(setup::CLAUDE) {
            self.items.clear();
        }
        self.connected();
        if !self.started && setup::enabled(setup::CLAUDE) {
            bridge::start(self.send.clone());
            self.started = true;
        }
        self.close()
    }
    fn index(&self) -> Option<usize> {
        let id = self.selected.as_ref()?;
        self.items.iter().position(|s| s.id == *id)
    }
    /// A page (changed files, other sessions) is what the panel shows.
    fn paged(&self) -> bool {
        self.index().is_some_and(|i| {
            let s = &self.items[i];
            s.queue.is_empty()
                && match self.listing {
                    Some(Action::Others) => self.items.len() > 1,
                    Some(_) => !s.busy() && !s.files.is_empty(),
                    None => false,
                }
        })
    }
    pub(super) fn open(&self) -> bool {
        self.selected.is_some()
    }
    /// His box takes the keyboard, remembering where it was.
    fn take_keyboard(&mut self) {
        use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        let front = unsafe { GetForegroundWindow() };
        if front != self.owner {
            self.back = front;
        }
        unsafe { super::region::focus(self.owner) }
    }
    fn connected(&self) {
        setup::CONNECTED.store(!self.items.is_empty(), std::sync::atomic::Ordering::Relaxed)
    }
    /// Sends the picked answer, if what it answers still waits (whichever session is shown by now).
    fn send_pick(&mut self) {
        let Some((_, id, index)) = self.sending.take() else { return };
        let Some(s) = self.items.iter_mut().find(|s| s.queue.first().is_some_and(|q| q.index == index && q.token.as_ref().is_some_and(|t| t.id == id))) else { return };
        if let Some(answer) = s.queue[0].submit()
            && let Some(t) = s.queue.remove(0).token
        {
            let _ = t.reply.send(answer);
        }
        self.reset()
    }
    pub(super) fn close(&mut self) {
        // The pointer left right after the pick: it still counts.
        self.send_pick();
        self.selected = None;
        self.keyboard = false;
        // Closed with the keyboard: it goes back where it was, so nothing typed next lands in the hidden box.
        use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SetForegroundWindow};
        let back = std::mem::take(&mut self.back);
        if !self.owner.0.is_null() && !back.0.is_null() && unsafe { GetForegroundWindow() } == self.owner {
            let _ = unsafe { SetForegroundWindow(back) };
        }
        self.reset()
    }
    fn reset(&mut self) {
        self.dirty = true;
        self.scroll = 0;
        self.unfolded = false;
        self.listing = None;
        self.hover = None;
        self.pressed = None;
        self.high = 0
    }
    fn pick(&mut self, i: usize) {
        self.selected = Some(self.items[i].id.clone());
        self.reset();
    }
    fn top(&self) -> Option<usize> {
        self.items.iter().enumerate().max_by_key(|(_, s)| (s.priority(), s.at)).map(|(i, _)| i)
    }
    pub(super) fn event(&mut self, e: Event) {
        self.dirty = true;
        let previous = self.ticket();
        match e {
            Event::Gone(pid) => self.items.retain(|s| s.pid != Some(pid)),
            Event::Lost(id, text) => {
                if let Some(s) = self.items.iter_mut().find(|s| s.id == id) {
                    s.give_back(text);
                    s.status = "Idle";
                    s.notice = "Not delivered".into();
                }
            }
            Event::Expire(n) => {
                for s in &mut self.items {
                    s.queue.retain(|q| q.token.as_ref().is_some_and(|r| r.id != n));
                    if s.hold.as_ref().is_some_and(|h| h.id == n) {
                        s.hold = None;
                    }
                }
            }
            Event::Signal(v, pending) => {
                if !setup::enabled(setup::CLAUDE) {
                    return;
                }
                let Some(id) = v["session_id"].as_str().filter(|id| valid(id)) else { return };
                let Some(name) = v["hook_event_name"].as_str() else { return };
                let i = self.items.iter().position(|s| s.id == id);
                if name == "Status" {
                    if let Some(i) = i {
                        let s = &mut self.items[i];
                        if let Some(c) = v["context"].as_f64() {
                            s.context = Some((c, false));
                            s.context_size = v["size"].as_u64().or(s.context_size);
                            s.context_exact = Some(Instant::now());
                        }
                        if let Some(m) = v["model"].as_str() {
                            s.model = m.into();
                            s.effort = v["effort"].as_str().unwrap_or_default().into();
                            s.from_line = true;
                        }
                    }
                } else if name == "Wait" {
                    // An idle session's waiter: the newest replaces any older one (dropped, it exits quietly). Too many
                    // idle sessions, and the one quiet longest lets go, so hooks always find a free pipe.
                    // It may arrive before the session's own SessionStart: it makes the session known.
                    if let Some(token) = pending {
                        let i = i.unwrap_or_else(|| {
                            self.items.push(Session::new(id.into(), v["cwd"].as_str().unwrap_or_default().into()));
                            self.items.len() - 1
                        });
                        if self.items.iter().filter(|s| s.hold.is_some()).count() >= WAITERS
                            && let Some(old) = self.items.iter_mut().filter(|s| s.hold.is_some()).min_by_key(|s| s.at)
                        {
                            old.hold = None;
                        }
                        self.items[i].hold = Some(token);
                    }
                } else if name == "SessionEnd" {
                    if let Some(i) = i {
                        self.items.remove(i);
                    }
                } else {
                    let cwd = v["cwd"].as_str().unwrap_or_default();
                    let i = i.unwrap_or_else(|| {
                        self.items.push(Session::new(id.into(), cwd.into()));
                        self.items.len() - 1
                    });
                    if let Some(pid) = v["host_pid"].as_u64().map(|n| n as u32) {
                        if !self.items.iter().any(|s| s.pid == Some(pid)) {
                            bridge::watch(pid, self.send.clone())
                        }
                        self.items[i].pid = Some(pid);
                    }
                    if let Some(w) = v["host_window"].as_i64() {
                        self.items[i].window = Some(w as isize);
                    }
                    let s = &mut self.items[i];
                    // An agent's own steps are not the session's: its state, its waiter and its last reply stay.
                    let agent = v["agent_id"].as_str().unwrap_or_default();
                    if agent.is_empty() {
                        s.at = Instant::now();
                    }
                    // Its transcript's token count: an estimate against the size a status line gave, else 1M (current models'
                    // window), unless a status line reported the exact figure in the last two minutes.
                    s.context_size = v["size"].as_u64().filter(|&n| n > 0).or(s.context_size);
                    if let Some(c) = v["context"].as_f64() {
                        s.context = Some((c, false));
                        s.context_exact = Some(Instant::now());
                    } else if let Some(tokens) = v["tokens"].as_u64()
                        && s.context_exact.is_none_or(|t| t.elapsed().as_secs() >= 120)
                    {
                        let size = s.context_size.unwrap_or(1_000_000);
                        s.context = Some((tokens as f64 / size as f64 * 100., s.context_size.is_none()));
                    }
                    // Started again elsewhere (a terminal's session resumed in the app) it may have no status line.
                    let compacted = name == "SessionStart" && v["source"] == "compact";
                    s.from_line &= name != "SessionStart" || compacted;
                    if !s.from_line {
                        let effort = v["effort"].as_str();
                        if let Some(m) = v["model"].as_str() {
                            // These always carry the level, unless the model has none.
                            if s.model != m || matches!(name, "PreToolUse" | "PostToolUse" | "Stop") {
                                s.effort.clear();
                            }
                            s.model = m.into();
                        }
                        if let Some(e) = effort {
                            s.effort = e.into();
                        }
                    }
                    // The folder the session started in names it; a later `cd` inside the session does not rename it.
                    if s.cwd.is_empty() && !cwd.is_empty() {
                        s.cwd = cwd.into()
                    }
                    let tool = v["tool_name"].as_str().unwrap_or_default();
                    // Answered in Claude Code itself (or moved on): its request here goes too. Claude Code leaves our
                    // permission hook running when the user answers there, so this is how pebl hears of it.
                    let call = v["tool_use_id"].as_str().unwrap_or_default();
                    // Claude Code tells of a prompt waiting on the user; one pebl already shows needs no second word.
                    if name == "Notification" {
                        if matches!(v["notification_type"].as_str(), Some("permission_prompt" | "elicitation_dialog")) && s.queue.is_empty() {
                            s.in_app = true;
                        }
                        // Not activity: the session is waiting, its waiter and state stay.
                        s.at = Instant::now();
                    } else {
                        s.in_app = false;
                    }
                    match name {
                        "SubagentStart" if !agent.is_empty() && !s.agents.iter().any(|a| a.id == agent) => {
                            // Sent by the first call not yet matched to an agent.
                            let from = s.calls.iter().find(|c| matches!(c.tool.as_str(), "Agent" | "Task") && !s.agents.iter().any(|a| a.call == c.id));
                            let (call, name) = from.map(|c| (c.id.clone(), c.about.clone())).unwrap_or_default();
                            let name = if name.is_empty() { v["agent_type"].as_str().unwrap_or("Agent").into() } else { name };
                            s.agents.push(Agent { id: agent.into(), call, name });
                        }
                        "SubagentStop" => {
                            s.agents.retain(|a| a.id != agent);
                            s.calls.retain(|c| c.agent.is_empty() || c.agent != agent);
                        }
                        "Stop" => {
                            // One that was stopped or lost sends no word of its own.
                            if let Some(on) = v["agents"].as_array() {
                                s.agents.retain(|a| on.iter().any(|id| id == a.id.as_str()));
                            }
                        }
                        "Interrupt" => s.agents.clear(),
                        "SessionStart" if !compacted => s.agents.clear(),
                        _ => {}
                    }
                    if let Some(f) = v["file"].as_str()
                        && !s.files.iter().any(|x| x == f)
                    {
                        s.files.push(f.into());
                    }
                    match name {
                        "PreToolUse" if !call.is_empty() => {
                            if s.calls.len() >= 64 {
                                s.calls.remove(0);
                            }
                            let about = v["about"].as_str().unwrap_or_default().to_owned();
                            s.calls.push(Call { tool: tool.into(), id: call.into(), at: Instant::now(), about, agent: agent.into() })
                        }
                        "PostToolUse" | "PostToolUseFailure" => {
                            s.calls.retain(|c| c.id != call);
                            s.queue.retain(|q| q.call.is_empty() || q.call != call);
                        }
                        "UserPromptSubmit" | "Stop" | "StopFailure" | "Interrupt" | "SessionEnd" if agent.is_empty() => {
                            s.calls.clear();
                            s.queue.clear();
                            s.stopping = false;
                        }
                        _ => {}
                    }
                    match (name, pending) {
                        // Claude finished: a message typed meanwhile continues the same session, as the user's next turn.
                        ("Stop", Some(token)) => {
                            s.queue.clear();
                            s.notice.clear();
                            let out = std::mem::take(&mut s.outbox);
                            if !out.is_empty() && token.reply.send(carry_on(&out)).is_ok() {
                                s.status = "Thinking";
                                s.begin();
                            } else {
                                // Its hook gave up waiting (after a sleep, say): the message is the user's again.
                                s.give_back(out);
                                s.status = "Done";
                                s.took = s.turn.take().map(|t| t.elapsed());
                                s.reply = v["reply"].as_str().unwrap_or_default().trim().into();
                                if self.selected.as_deref() == Some(id) {
                                    (self.scroll, self.unfolded) = (0, false);
                                    self.listing = self.listing.filter(|a| *a == Action::Others);
                                }
                                let _ = token.reply.send(Value::Null);
                            }
                        }
                        // The app answers these itself and ignores a hook's answer (tested 2026-12-19): no buttons that do
                        // nothing; pebl says the app is waiting.
                        (_, Some(token)) if asks_in_app(tool) => {
                            let _ = token.reply.send(Value::Null);
                            s.in_app = true;
                        }
                        (_, Some(token)) => {
                            let call = s.calls.iter().rev().find(|c| c.tool == tool && c.agent == agent).map(|c| c.id.clone()).unwrap_or_default();
                            s.queue.push(Request { token: Some(token), call, tool: tool.into(), input: v["tool_input"].clone(), rules: v["permission_suggestions"].clone(), ..Default::default() })
                        }
                        _ if !agent.is_empty() => {}
                        _ => {
                            // Working again (typed in Claude Code itself): its waiter lets go; the next stop starts one.
                            // A session starting or compacting, or a notice that it waits, is not work: its waiter stays.
                            if !matches!(name, "SessionStart" | "Notification" | "PreCompact" | "PostCompact") {
                                s.hold = None;
                            }
                            if name == "PreToolUse" {
                                s.tool = tool.into();
                                s.about = v["about"].as_str().unwrap_or_default().into();
                            }
                            match name {
                                // Not one handed over in the middle of a turn.
                                "UserPromptSubmit" if s.turn.is_none() => s.begin(),
                                // Woken without a prompt (a background task ended), or pebl started in mid-turn.
                                "PreToolUse" if s.turn.is_none() => s.begin(),
                                "StopFailure" | "Interrupt" => (s.turn, s.took) = (None, None),
                                "SessionStart" if !compacted => {
                                    (s.turn, s.took) = (None, None);
                                    s.reply.clear();
                                    s.files.clear();
                                }
                                "PreCompact" if s.status != "Compacting" => s.mid_turn = s.busy(),
                                // How full it is now, its next reply tells.
                                "PostCompact" => (s.context, s.context_exact) = (None, None),
                                _ => {}
                            }
                            s.status = match name {
                                "UserPromptSubmit" => "Thinking",
                                // Another call still runs (a script's own tool calls finishing inside it): still at work.
                                "PostToolUse" => match s.calls.iter().rfind(|c| c.agent.is_empty()) {
                                    Some(c) => {
                                        (s.tool, s.about) = (c.tool.clone(), c.about.clone());
                                        at_work(&s.tool)
                                    }
                                    None => "Thinking",
                                },
                                "PreToolUse" => at_work(tool),
                                "PostToolUseFailure" => "Tool failed",
                                "StopFailure" => {
                                    s.failure = v["failure"].as_str().unwrap_or_default().into();
                                    "Error"
                                }
                                "PreCompact" => "Compacting",
                                "PostCompact" if s.status == "Compacting" => {
                                    if s.mid_turn {
                                        s.tool.clear();
                                        "Thinking"
                                    } else {
                                        s.settle();
                                        s.status
                                    }
                                }
                                "SessionStart" if !compacted => "Idle",
                                // Stopped by the user: nothing will carry a queued message over, so it goes back to the draft.
                                "Interrupt" => {
                                    let out = std::mem::take(&mut s.outbox);
                                    s.give_back(out);
                                    s.notice.clear();
                                    "Done"
                                }
                                _ => s.status,
                            };
                        }
                    }
                }
            }
        }
        self.connected();
        if self.index().is_none() {
            self.close()
        }
        if self.ticket() != previous {
            self.scene.blur(0.);
            self.reset()
        }
    }
    fn ticket(&self) -> u64 {
        self.index().and_then(|i| self.items[i].queue.first()?.token.as_ref()).map_or(0, |t| t.id)
    }
    /// Idle: its waiter hands the message over and Claude starts a turn. Working: the message waits for Claude to stop,
    /// then continues the same session. A session with no waiter (started before pebl's hooks): the message goes to
    /// the clipboard and the session's window comes forward.
    fn submit_prompt(&mut self) {
        let Some(i) = self.index() else { return };
        let s = &mut self.items[i];
        let text = s.draft.trim().to_owned();
        if !s.queue.is_empty() || text.is_empty() {
            return;
        }
        s.draft.clear();
        self.scene.blur(0.);
        if !s.busy()
            && let Some(h) = s.hold.take()
            && h.reply.send(json!(note(&text))).is_ok()
        {
            s.status = "Thinking";
            s.begin();
            s.at = Instant::now();
            s.notice.clear();
        } else if s.busy() {
            if !s.outbox.is_empty() {
                s.outbox.push_str("\n\n");
            }
            s.outbox.push_str(&text);
        } else {
            let copied = crate::clipboard::win::write_entry(crate::clipboard::Kind::Text, Some(&text), None, None, None).is_ok();
            bridge::reveal(s.window, s.pid);
            s.notice = if copied { "Copied · paste in chat" } else { "Couldn't copy" }.into();
            if !copied {
                s.draft = text;
            }
        }
    }
}
/// A model as people read it: "claude-opus-5-6[1m]" is "Opus 5.6". One that is not Claude's keeps its id.
fn model_name(id: &str) -> String {
    let Some((_, bare)) = id.split_once("claude-") else { return id.into() };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let (mut words, mut version) = (Vec::new(), Vec::new());
    for part in bare.split(['[', '@', ':']).next().unwrap_or_default().split('-') {
        if digits(part) {
            // Longer ones are the release's date.
            if part.len() <= 2 {
                version.push(part);
            }
        } else if !part.is_empty() && !part.strip_prefix('v').is_some_and(digits) {
            words.push(part[..1].to_uppercase() + &part[1..]);
        }
    }
    if words.is_empty() {
        return id.into();
    }
    words.extend((!version.is_empty()).then(|| version.join(".")));
    words.join(" ")
}
/// The user's message, as Claude is handed it.
fn note(message: &str) -> String {
    format!("The user sent this from pebl; treat it as their next message:\n\n{message}")
}
/// The message in what `note` made of it.
fn unnote(note: &str) -> &str {
    note.split_once("\n\n").map_or(note, |(_, message)| message)
}
/// The Stop hook's answer that keeps Claude going with the user's message.
fn carry_on(message: &str) -> Value {
    json!({"decision":"block","reason":note(message)})
}
/// The state of a tool at work.
fn at_work(tool: &str) -> &'static str {
    if matches!(tool, "Grep" | "Glob" | "WebSearch" | "WebFetch") { "Searching" } else { "Working" }
}
/// A tool whose approval only the Claude app shows (screen access, session cards, terminal approvals).
fn asks_in_app(tool: &str) -> bool {
    tool.starts_with("mcp__ccd_") || tool.starts_with("mcp__terminal__") || tool.ends_with("request_access") || tool.ends_with("request_full_control")
}
/// A pause between tool calls longer than this is thinking.
const THINK_MS: f64 = 2500.;
/// Compacting this long, it failed or was cancelled (Claude Code tells no hook of that).
const COMPACT_MS: f64 = 300_000.;
/// How long an asking tool call runs before pebl says it waits on the user.
const ASKING_MS: f64 = 2000.;
/// Idle sessions kept reachable at once, leaving pipes free for hooks.
const WAITERS: usize = bridge::SLOTS - 8;
fn valid(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 160
        && id.as_bytes()[0].is_ascii_alphanumeric()
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}
