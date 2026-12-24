use super::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use crate::search::{
    proto::frame,
    win::pipe::{self, Pipe},
};
use std::{
    io::{self, Read, Write},
    sync::atomic::{AtomicU64, Ordering::Relaxed},
    time::Duration,
};
const LIMIT: u32 = 1024 * 1024;
/// What Claude Code hands a hook holds the tool's whole output; only a few short fields of it go on to pebl.
const HOOK_LIMIT: u64 = 64 * LIMIT as u64;
static NEXT: AtomicU64 = AtomicU64::new(1);
/// Sessions the user stopped from pebl: their next hook answers `continue: false`, and Claude stops there.
static STOPS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
pub(super) fn stop(session: &str) {
    if let Ok(mut s) = STOPS.lock()
        && !s.iter().any(|x| x == session)
    {
        s.push(session.into())
    }
}
pub(super) fn address() -> Option<(String, String)> {
    let me = pipe::open_process(std::process::id()).ok()?;
    let sid = pipe::user(&me).ok()?.1;
    let mut session = 0;
    unsafe {
        windows::Win32::System::RemoteDesktop::ProcessIdToSessionId(
            std::process::id(),
            &mut session,
        )
    }
    .ok()?;
    Some((format!(r"\\.\pipe\pebl-companion-{sid}-{session}"), sid))
}
/// Pipe instances: each idle session's waiter keeps one (see `WAITERS`), the rest serve hooks as they come.
pub(super) const SLOTS: usize = 24;
/// A hook's way to the running pebl: a free slot, and only if this same program is behind it.
fn connect() -> Option<Pipe> {
    let (base, _) = address()?;
    let link = (0..SLOTS).find_map(|i| Pipe::client(&format!("{base}-{i}")).ok())?;
    pipe::same_program(&crate::process_path(link.server_process()?)?).then_some(link)
}
/// `pebl --agent-hook claude [wait]`. `wait`: Claude Code's background (asyncRewake) Stop hook, which keeps the idle
/// session reachable: it waits for a message from pebl, then hands it over (stderr, exit 2) and Claude starts a turn.
pub fn hook(provider: Option<String>, wait: bool) -> Option<()> {
    if provider.as_deref() != Some("claude") || !setup::enabled(setup::CLAUDE) {
        return None;
    }
    // `claude -p` and the Agent SDK wait for every hook, background ones too, before they start and before they end: a
    // waiter there hung them for good (measured 2026-12-21). Nobody messages those from pebl.
    if wait && std::env::var("CLAUDE_CODE_ENTRYPOINT").is_ok_and(|e| e.starts_with("sdk-")) {
        return None;
    }
    let link = connect()?;
    let mut bytes = Vec::new();
    io::stdin()
        .take(HOOK_LIMIT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > HOOK_LIMIT {
        return None;
    }
    // Activity packets never forward prompts, transcripts, or tool output: only what a tool is at, in a few words, and the
    // reply a turn ended with (kept in memory, shown in Clawd's panel).
    let mut v: Value = serde_json::from_slice(&bytes).ok()?;
    // Only a number from the transcript: how many tokens its last reply had in context.
    // How full its context is, as Claude Code reports it to every hook; else counted from the transcript's tail.
    let window = v["context_window"].take();
    let tokens = (!wait && window["used_percentage"].is_null() && matches!(v["hook_event_name"].as_str(), Some("Stop" | "PostToolUse" | "SessionStart"))).then(|| v["transcript_path"].as_str().and_then(context_tokens)).flatten();
    let permission = v["hook_event_name"] == "PermissionRequest";
    // Why a turn failed, as one word (the error itself stays here): its text, less paths, searched for the usual kinds.
    let failure = (v["hook_event_name"] == "StopFailure").then(|| {
        let mut e = v.clone();
        for k in ["transcript_path", "cwd", "scratchpad_dir"] {
            e[k] = Value::Null;
        }
        let t = e.to_string().to_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| t.contains(w));
        if has(&["rate_limit", "usage limit", "limit reached", "usage_limit"]) {
            "limit"
        } else if has(&["overloaded"]) {
            "overloaded"
        } else if has(&["authentication", "unauthorized", "oauth", "login"]) {
            "auth"
        } else if has(&["billing", "credit balance"]) {
            "billing"
        } else {
            ""
        }
    });
    let (model, effort) = engine(&v);
    let subagent = v["agent_id"].is_string();
    let about = (v["hook_event_name"] == "PreToolUse").then(|| about(&v));
    let reply = (v["hook_event_name"] == "Stop").then(|| v["last_assistant_message"].as_str().map(|t| t.chars().take(100_000).collect::<String>())).flatten();
    let file = (v["hook_event_name"] == "PostToolUse").then(|| edited(&v)).flatten();
    // The agents still running as the turn ends.
    let agents = v["background_tasks"].as_array().map(|a| a.iter().filter(|t| t["type"] == "subagent" && t["status"] == "running").map(|t| t["id"].clone()).collect::<Vec<_>>());
    v.as_object_mut()?.retain(|k, _| {
        matches!(
            k.as_str(),
            "session_id" | "cwd" | "hook_event_name" | "tool_name" | "tool_use_id" | "notification_type" | "source" | "agent_id" | "agent_type"
        ) || (permission && matches!(k.as_str(), "tool_input" | "permission_suggestions"))
    });
    // The folder the session started in: `cwd` follows every `cd` inside it, and pebl may first hear of it after one.
    if let Ok(dir) = std::env::var("CLAUDE_PROJECT_DIR")
        && !dir.is_empty()
    {
        v["cwd"] = json!(dir);
    }
    if wait {
        v["hook_event_name"] = json!("Wait");
    }
    if let Some(f) = failure {
        v["failure"] = json!(f);
    }
    v["about"] = json!(about);
    v["reply"] = json!(reply);
    v["file"] = json!(file);
    v["agents"] = json!(agents);
    v["model"] = json!(model);
    v["effort"] = json!(effort);
    let host = host();
    v["host_pid"] = json!(host);
    v["host_window"] = json!(host.and_then(console_window).map(|w| w.0 as isize));
    if let Some(n) = tokens {
        v["tokens"] = json!(n);
    }
    if let Some(c) = window["used_percentage"].as_f64() {
        v["context"] = json!(c);
    }
    // Its window's size, for the share its tokens take (a subagent's is its own).
    if !subagent {
        v["size"] = json!(window["context_window_size"].as_u64());
    }
    if !link.write_all(&frame(0, &serde_json::to_vec(&v).ok()?)) {
        return None;
    }
    if wait {
        // It may wait for hours: hand its pages back first.
        use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
        let _ = unsafe { SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX) };
    }
    let (_, data) = link.read_frame(LIMIT)?;
    link.write_all(&[1]);
    if wait {
        if let Some(message) = serde_json::from_slice::<Value>(&data).ok().as_ref().and_then(Value::as_str) {
            let _ = io::stderr().write_all(message.as_bytes());
            std::process::exit(2);
        }
    } else if !data.is_empty() {
        io::stdout().write_all(&data).ok()?
    }
    Some(())
}
/// The file a finished tool call changed (Claude's own plan files aside).
pub(super) fn edited(v: &Value) -> Option<String> {
    let path = matches!(v["tool_name"].as_str()?, "Edit" | "MultiEdit" | "Write" | "NotebookEdit").then(|| v["tool_input"]["file_path"].as_str().or(v["tool_input"]["notebook_path"].as_str())).flatten()?;
    (!path.replace('\\', "/").contains("/.claude/plans/")).then(|| path.to_owned())
}
/// What a tool call is at, in a few words: the file's name, the site, or Claude's own description of it ("": unknown).
pub(super) fn about(v: &Value) -> String {
    let (tool, input) = (v["tool_name"].as_str().unwrap_or_default(), &v["tool_input"]);
    let text = |k: &str| input[k].as_str().filter(|t| !t.trim().is_empty());
    if tool.starts_with("mcp__") {
        return String::new();
    }
    let file = text("file_path").or(text("notebook_path")).map(|p| p.rsplit(['/', '\\']).next().unwrap_or(p));
    let site = text("url").map(|u| u.split_once("://").map_or(u, |(_, rest)| rest).split(['/', '?', '#']).next().unwrap_or(u));
    let words = file.or(site).or_else(|| ["description", "query", "pattern", "skill"].into_iter().find_map(text)).unwrap_or_default();
    words.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(80).collect()
}
/// The session's model (its id) and effort level, as Claude Code tells its hooks; not a subagent's own.
pub(super) fn engine(v: &Value) -> (Option<String>, Option<String>) {
    if v["agent_id"].is_string() {
        return (None, None);
    }
    let text = |v: &Value| v.as_str().map(str::to_owned);
    (text(&v["model"]), text(&v["effort"]["level"]))
}
/// Updating itself, Claude Code renames the exe still running to "claude.exe.old.<time>.<pid>".
pub(super) fn is_claude(exe: &Path) -> bool {
    exe.file_name().is_some_and(|n| n.to_string_lossy().to_ascii_lowercase().starts_with("claude.exe"))
}
/// Every running process's parent.
fn parents() -> Option<std::collections::HashMap<u32, u32>> {
    use windows::Win32::System::Diagnostics::ToolHelp::*;
    let mut parents = std::collections::HashMap::new();
    unsafe {
        let snapshot = pipe::Handle(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?);
        let mut row = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot.0, &mut row).is_ok();
        while more {
            parents.insert(row.th32ProcessID, row.th32ParentProcessID);
            more = Process32NextW(snapshot.0, &mut row).is_ok();
        }
    }
    Some(parents)
}
fn host() -> Option<u32> {
    let parents = parents()?;
    // Claude runs hooks from a helper claude.exe under the one the user started: the outermost owns the console
    // (its terminal window) and lives as long as the session.
    let (mut pid, mut found) = (std::process::id(), None);
    for _ in 0..8 {
        pid = *parents.get(&pid)?;
        match crate::process_path(pid) {
            Some(exe) if is_claude(&exe) => found = Some(pid),
            _ if found.is_some() => break,
            _ => {}
        }
    }
    found
}
pub fn watch(pid: u32, send: Sink) {
    std::thread::spawn(move || {
        if let Ok(handle) = pipe::open_process(pid) {
            pipe::signalled(&handle, u32::MAX);
        }
        send(Event::Gone(pid))
    });
}
pub fn start(send: Sink) {
    if let Some((base, sid)) = address() {
        std::thread::spawn(move || listen(&base, &sid, send));
    }
}
/// Listens on every free slot at once; a hook gets a thread of its own only while it is served.
pub(super) fn listen(base: &str, sid: &str, send: Sink) -> Option<()> {
    use windows::Win32::System::Threading::{INFINITE, ResetEvent, SetEvent, WaitForMultipleObjects};
    let open = |i: usize| Some((i, Pipe::server(&format!("{base}-{i}"), sid).ok()?.listen()?));
    let freed = Arc::new(pipe::event().ok()?);
    let (tx, rx) = std::sync::mpsc::channel();
    let mut slots: Vec<_> = (0..SLOTS).filter_map(open).collect();
    loop {
        let events: Vec<_> = slots.iter().map(|(_, l)| l.event()).chain([freed.0]).collect();
        let n = unsafe { WaitForMultipleObjects(&events, false, INFINITE) }.0 as usize;
        if n < slots.len() {
            let (i, link) = slots.swap_remove(n);
            let (send, tx, freed) = (send.clone(), tx.clone(), freed.clone());
            std::thread::spawn(move || {
                if link.same() {
                    let _ = serve(&link.pipe, &send);
                }
                drop(link);
                let _ = tx.send(i);
                let _ = unsafe { SetEvent(freed.0) };
            });
        } else if n == slots.len() {
            unsafe { ResetEvent(freed.0) }.ok()?;
            slots.extend(rx.try_iter().filter_map(open));
        } else {
            return None;
        }
    }
}
pub(super) fn serve(link: &Pipe, send: &Sink) -> Option<()> {
    let (_, b) = link.read_frame(LIMIT)?;
    let v: Value = serde_json::from_slice(&b).ok()?;
    let name = v["hook_event_name"].as_str()?;
    let hands_over = matches!(name, "Wait" | "Stop").then(|| v["session_id"].as_str().map(str::to_owned)).flatten();
    // Stopped from pebl: Claude's next tool step is refused with word that the user stopped it, so it ends its turn the
    // usual way (its Stop hook still runs: pebl shows it done, and its waiter starts). `continue: false` would skip all
    // that. The turn ending, or a new prompt, clears a stop not yet used.
    let halts = matches!(name, "PreToolUse" | "PostToolUse" | "PostToolUseFailure");
    let stopping = (halts || matches!(name, "Stop" | "StopFailure" | "SessionEnd" | "UserPromptSubmit"))
        && STOPS.lock().is_ok_and(|mut s| {
            let before = s.len();
            s.retain(|x| v["session_id"] != x.as_str());
            s.len() < before
        });
    // Each waits on the island: an answer to the request (a minute; ten for a plan), a message typed while Claude worked (answered at
    // once), or an idle session's next message (no limit). Each ends at once if its hook process goes.
    let response = if matches!(name, "PermissionRequest" | "Stop" | "Wait") {
        request(send, v.clone(), match name { "Wait" => 0, "Stop" => 9, _ if v["tool_name"] == "ExitPlanMode" => 600, _ => 58 }, link.client_process())
    } else {
        let pre = name == "PreToolUse";
        send(Event::Signal(v, None));
        const WHY: &str = "The user pressed Stop in pebl. Don't continue: end your turn now with one short line, and wait for their next message.";
        match (stopping && halts, pre) {
            (true, true) => json!({"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": "deny", "permissionDecisionReason": WHY}}),
            (true, false) => json!({"decision": "block", "reason": WHY}),
            _ => Value::Null,
        }
    };
    let data = if response.is_null() {
        vec![]
    } else {
        serde_json::to_vec(&response).ok()?
    };
    // A message the hook did not take (its session just ended, or its wait was over) goes back to the user.
    if !(link.write_all(&frame(0, &data)) && link.read_exact(&mut [0]))
        && let (Some(session), Some(text)) = (hands_over, response.as_str().or(response["reason"].as_str()))
    {
        send(Event::Lost(session, unnote(text).into()));
    }
    Some(())
}
/// Waits for the island's answer, up to `seconds` (0: for as long as the hook lives).
pub fn request(send: &Sink, v: Value, seconds: u64, client: Option<u32>) -> Value {
    let (tx, rx) = std::sync::mpsc::channel();
    let id = NEXT.fetch_add(1, Relaxed);
    if let Some(Ok(hook)) = client.map(pipe::open_process) {
        let send = send.clone();
        std::thread::spawn(move || {
            pipe::signalled(&hook, u32::MAX);
            send(Event::Expire(id))
        });
    }
    send(Event::Signal(
        v,
        Some(Pending {
            id,
            reply: tx,
        }),
    ));
    let result = if seconds == 0 { rx.recv().unwrap_or_default() } else { rx.recv_timeout(Duration::from_secs(seconds)).unwrap_or_default() };
    send(Event::Expire(id));
    result
}
pub fn decision(allow: bool) -> Value {
    json!({"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":if allow{"allow"}else{"deny"}}}})
}
/// Brings forward a session's window: its terminal (`window`, from its hooks), else the one hosting Claude process `pid`
/// (the Claude app).
pub fn reveal(window: Option<isize>, pid: Option<u32>) -> bool {
    let terminal = window.map(|w| HWND(w as *mut _)).filter(|&w| unsafe { IsWindow(Some(w)).as_bool() });
    terminal.or_else(|| host_window(pid?)).is_some_and(|window| unsafe {
        if IsIconic(window).as_bool() {
            // Minimized: restored and brought forward as Alt+Tab does, which also reaches an elevated terminal (a plain
            // restore from pebl is refused there).
            SwitchToThisWindow(window, true);
            return true;
        }
        SetForegroundWindow(window).as_bool()
    })
}
/// The terminal window of the console Claude process `pid` runs in. Windows Terminal is no ancestor of a shell handed
/// over to it (opened from Start), so its window is found through the console: Windows Terminal owns the console's
/// stand-in window, conhost's is the window itself. None for the app's sessions, whose console has no visible window.
/// Asked in the hook: it runs at Claude's own level, and an elevated terminal refuses pebl itself (access denied).
fn console_window(pid: u32) -> Option<HWND> {
    use windows::Win32::System::Console::{AttachConsole, FreeConsole, GetConsoleWindow, SetConsoleCtrlHandler};
    unsafe {
        // pebl has no console of its own; while it borrows this one, a Ctrl+C typed there must not end it.
        let _ = SetConsoleCtrlHandler(None, true);
        // Any console pebl was left attached to is let go first: a process can only be in one at a time.
        let _ = FreeConsole();
        AttachConsole(pid).ok()?;
        let console = GetConsoleWindow();
        let _ = FreeConsole();
        let root = GetAncestor(console, GA_ROOTOWNER);
        (!root.is_invalid() && IsWindowVisible(root).as_bool()).then_some(root)
    }
}
/// The window hosting Claude process `pid` (its terminal or the Claude app): the nearest ancestor with a visible
/// top-level window.
pub fn host_window(pid: u32) -> Option<HWND> {
    let parents = parents()?;
    let mut p = pid;
    for _ in 0..8 {
        if let Some(window) = window_of(p) {
            return Some(window);
        }
        match parents.get(&p) {
            Some(&parent) if parent != 0 && parent != p => p = parent,
            _ => break,
        }
    }
    None
}
fn window_of(pid: u32) -> Option<HWND> {
    unsafe extern "system" fn each(window: HWND, data: LPARAM) -> windows::core::BOOL {
        let found = unsafe { &mut *(data.0 as *mut (u32, Option<HWND>)) };
        let mut owner = 0;
        unsafe {
            GetWindowThreadProcessId(window, Some(&mut owner));
            if owner == found.0 && IsWindowVisible(window).as_bool() && GetWindow(window, GW_OWNER).is_err() && GetWindowTextLengthW(window) > 0 {
                found.1 = Some(window);
                return false.into();
            }
        }
        true.into()
    }
    let mut found = (pid, None);
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut found as *mut _ as isize));
    }
    found.1
}
/// `pebl --agent-status [pipe]`, Claude Code's status line: hands its data on unchanged (`pipe`: to the user's own status
/// line command after the `|`), then tells the island only how full its context is, its model and its effort level.
pub fn status(mode: Option<String>) -> Option<()> {
    let mut bytes = Vec::new();
    io::stdin().take(LIMIT as u64 + 1).read_to_end(&mut bytes).ok()?;
    if mode.as_deref() == Some("pipe") {
        let mut out = io::stdout();
        out.write_all(&bytes).ok()?;
        out.flush().ok()?;
    }
    if bytes.len() > LIMIT as usize || !setup::enabled(setup::CLAUDE) {
        return None;
    }
    let s: Value = serde_json::from_slice(&bytes).ok()?;
    let v = json!({
        "hook_event_name": "Status",
        "session_id": s["session_id"],
        "cwd": s["cwd"],
        "context": s["context_window"]["used_percentage"],
        "size": s["context_window"]["context_window_size"],
        "model": s["model"]["id"],
        "effort": s["effort"]["level"],
    });
    let link = connect()?;
    if !link.write_all(&frame(0, &serde_json::to_vec(&v).ok()?)) {
        return None;
    }
    link.read_frame(LIMIT)?;
    link.write_all(&[1]);
    Some(())
}
/// The tokens in context after a session's latest reply, from the end of its transcript (its last assistant entry's
/// usage: input, cache reads and writes, output). Reads only the last 256 KB, and only numbers.
fn context_tokens(path: &str) -> Option<u64> {
    use std::io::{Seek, SeekFrom};
    if !path.ends_with(".jsonl") {
        return None;
    }
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.seek(SeekFrom::End(0)).ok()?;
    f.seek(SeekFrom::Start(len.saturating_sub(256 * 1024))).ok()?;
    let mut tail = Vec::new();
    f.read_to_end(&mut tail).ok()?;
    tail.split(|&b| b == b'\n').rev().filter(|l| l.windows(9).any(|w| w == b"\"usage\":{")).find_map(|line| {
        let entry: Value = serde_json::from_slice(line).ok()?;
        let u = entry.get("message").filter(|_| entry["type"] == "assistant")?.get("usage")?;
        let n = |k: &str| u[k].as_u64().unwrap_or(0);
        Some(n("input_tokens") + n("cache_creation_input_tokens") + n("cache_read_input_tokens") + n("output_tokens"))
    })
}
#[test]
fn reads_context_tokens() {
    let path = std::env::temp_dir().join(format!("pebl-transcript-{}.jsonl", std::process::id()));
    let lines = [
        json!({"type":"assistant","message":{"usage":{"input_tokens":5,"cache_read_input_tokens":100,"output_tokens":1}}}),
        json!({"type":"user","message":{"content":"secret"}}),
        json!({"type":"assistant","message":{"usage":{"input_tokens":2,"cache_creation_input_tokens":48,"cache_read_input_tokens":642691,"output_tokens":561}}}),
        json!({"type":"user","message":{"content":"tool result"}}),
    ];
    std::fs::write(&path, lines.iter().map(Value::to_string).collect::<Vec<_>>().join("\n")).unwrap();
    assert_eq!(context_tokens(path.to_str().unwrap()), Some(643302));
    assert_eq!(context_tokens("C:/not-a-transcript.txt"), None);
    let _ = std::fs::remove_file(path);
}
