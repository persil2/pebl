use super::*;
use std::{
    env, fs, io,
    path::PathBuf,
    sync::OnceLock,
    sync::atomic::{AtomicBool, AtomicU8, Ordering::Relaxed},
};

pub const CLAUDE: usize = 11;
pub const BANNERS: usize = 12;
pub const MOTION: usize = 13;
pub(super) static CONNECTED: AtomicBool = AtomicBool::new(false);
pub fn hint() -> String {
    let status = if CONNECTED.load(Relaxed) { "Following your Claude Code sessions · Win + Alt + C to message" } else { "Shows your Claude Code sessions · Win + Alt + C to message" };
    status.into()
}
static FLAGS: OnceLock<AtomicU8> = OnceLock::new();
fn prefs() -> PathBuf {
    PathBuf::from(env::var_os("APPDATA").unwrap_or_default()).join("pebl/agents.json")
}
fn flags() -> &'static AtomicU8 {
    // Everything on until the user turns something off.
    FLAGS.get_or_init(|| AtomicU8::new(fs::read(prefs()).ok().and_then(|b| serde_json::from_slice::<u8>(&b).ok()).unwrap_or(7)))
}
pub fn enabled(n: usize) -> bool {
    flags().load(Relaxed) & (1 << (n - CLAUDE)) != 0
}
/// Claude Code's user settings, or None when Claude Code was never used here.
fn config() -> Option<PathBuf> {
    let dir = env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(env::var_os("USERPROFILE")?).join(".claude")))?;
    (dir.is_absolute() && dir.is_dir()).then(|| dir.join("settings.json"))
}
const SUFFIX: &str = " --agent-hook claude";
const EVENTS: [&str; 15] = ["SubagentStart", "SubagentStop", "PreCompact", "PostCompact", "SessionStart", "UserPromptSubmit", "PreToolUse", "PostToolUse", "PostToolUseFailure", "PermissionRequest", "Notification", "Stop", "StopFailure", "Interrupt", "SessionEnd"];
const STATUS: &str = " --agent-status";
const CAP: &str = "CLAUDE_CODE_STOP_HOOK_BLOCK_CAP";
const CAP_VALUE: &str = "1000";
/// Whether Claude Code finds Git Bash here. Without it, it runs the status line in PowerShell, which can't read the
/// wrapped command: the status line is then left alone, and contexts are read from the hooks and transcripts only.
fn git_bash() -> bool {
    let file = |p: PathBuf| p.is_file();
    env::var_os("CLAUDE_CODE_GIT_BASH_PATH").is_some_and(|p| file(p.into()))
        || env::var_os("ProgramFiles").is_some_and(|p| file(PathBuf::from(p).join("Git/bin/bash.exe")))
        || env::var_os("PATH").is_some_and(|p| env::split_paths(&p).any(|d| file(d.join("git.exe")) && d.ancestors().any(|a| file(a.join("bin/bash.exe")))))
}
fn merge(root: &mut Value, on: bool, exe: &str, bash: bool) -> io::Result<()> {
    let bad = || io::Error::from(io::ErrorKind::InvalidData);
    let hooks = root.as_object_mut().ok_or_else(bad)?.entry("hooks").or_insert(json!({})).as_object_mut().ok_or_else(bad)?;
    // Started directly (no shell between): lighter, and the same in Git Bash, PowerShell or neither.
    let hook = |extra: Option<&str>| {
        let args: Vec<&str> = ["--agent-hook", "claude"].into_iter().chain(extra).collect();
        json!({"type":"command","command":exe,"args":args})
    };
    for name in EVENTS {
        if !on && !hooks.contains_key(name) {
            continue;
        }
        let list = hooks.entry(name).or_insert(json!([])).as_array_mut().ok_or_else(bad)?;
        // Any pebl's hook goes, wherever that pebl was installed.
        list.retain_mut(|group| {
            let Some(items) = group.get_mut("hooks").and_then(Value::as_array_mut) else { return true };
            let count = items.len();
            items.retain(|v| !ours(v));
            count == 0 || !items.is_empty()
        });
        if on {
            let mut now = hook(None);
            now["timeout"] = json!(match name {
                // A plan takes a while to read; pebl itself lets other requests go after a minute.
                "PermissionRequest" => 605,
                "Stop" => 10,
                _ => 5,
            });
            let mut items = vec![now];
            if matches!(name, "Stop" | "SessionStart") {
                // The idle session's waiter, in the background: a message from pebl wakes Claude. Started as a session
                // opens too, so a fresh one is reachable before its first reply. After a day it ends, and pebl falls back
                // to copying the message.
                let mut wait = hook(Some("wait"));
                wait["asyncRewake"] = json!(true);
                wait["timeout"] = json!(86400);
                items.push(wait);
            }
            list.push(json!({ "hooks": items }))
        }
        if list.is_empty() {
            hooks.remove(name);
        }
    }
    if hooks.is_empty() {
        root.as_object_mut().ok_or_else(bad)?.remove("hooks");
    }
    // Messages typed while Claude works continue its turn; past 8 in a row Claude Code would end it. Only ever pebl's own value.
    let env = root.as_object_mut().ok_or_else(bad)?.entry("env").or_insert(json!({}));
    let env = env.as_object_mut().ok_or_else(bad)?;
    if on {
        env.entry(CAP).or_insert(json!(CAP_VALUE));
    } else if env.get(CAP) == Some(&json!(CAP_VALUE)) {
        env.remove(CAP);
    }
    if env.is_empty() {
        root.as_object_mut().ok_or_else(bad)?.remove("env");
    }
    // The status line feeds pebl how full each context is: pebl wraps the user's own command (handing it the same
    // input) and puts it back as it was when turned off.
    let current = root["statusLine"]["command"].as_str().map(str::to_owned);
    let wrapped = current.as_deref().and_then(|c| c.find(STATUS).filter(|&i| c[..i].contains("pebl")).map(|i| c[i + STATUS.len()..].strip_prefix(" pipe | ").map(str::to_owned)));
    let theirs = match &wrapped {
        Some(inner) => inner.clone(),
        None => current.clone(),
    };
    let line = root.as_object_mut().ok_or_else(bad)?;
    if on && bash {
        let ours = format!("\"{exe}\"{STATUS}");
        let command = theirs.map_or(ours.clone(), |t| format!("{ours} pipe | {t}"));
        let entry = line.entry("statusLine").or_insert(json!({"type":"command"}));
        entry.as_object_mut().ok_or_else(bad)?.insert("command".into(), json!(command));
    } else if wrapped.is_some() {
        match theirs {
            Some(t) => {
                line["statusLine"]["command"] = json!(t);
            }
            None => {
                line.remove("statusLine");
            }
        }
    }
    Ok(())
}
fn write(path: &std::path::Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write;
    fs::create_dir_all(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    let temp = path.with_extension(format!("pebl-{}.tmp", std::process::id()));
    let mut f = fs::File::create_new(&temp)?;
    let result = (|| {
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}
/// Adds (or removes) pebl's hooks in Claude Code's settings; a file that already says so is left untouched.
pub(super) fn install(on: bool) -> io::Result<()> {
    let Some(path) = config() else { return Ok(()) };
    let old = match fs::read(&path) {
        Ok(b) => Some(b),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    if old.is_none() && !on {
        return Ok(());
    }
    let before: Value = serde_json::from_slice(old.as_deref().unwrap_or(b"{}"))?;
    let exe = env::current_exe()?.to_string_lossy().replace('\\', "/");
    if exe.contains(['$', '%', '\x60', '!', '"']) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut root = before.clone();
    merge(&mut root, on, &exe, git_bash())?;
    if root == before {
        return Ok(());
    }
    if let Some(b) = old {
        // The file as it was before pebl first changed it, kept for good; and a dated copy before every change (the
        // last five).
        let backup = path.with_extension("json.pebl.bak");
        if !backup.exists() {
            write(&backup, &b)?;
        }
        let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        let stamp = format!("{}{:02}{:02}-{:02}{:02}{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond);
        write(&path.with_extension(format!("json.pebl-{stamp}.bak")), &b)?;
        if let Some(dir) = path.parent()
            && let Ok(entries) = fs::read_dir(dir)
        {
            let mut dated: Vec<PathBuf> = entries
                .filter_map(|e| Some(e.ok()?.path()))
                .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("settings.json.pebl-") && n.ends_with(".bak")))
                .collect();
            dated.sort();
            for old in dated.iter().rev().skip(5) {
                let _ = fs::remove_file(old);
            }
        }
    }
    // A link (dotfiles kept elsewhere) stays one: the file it points to is written.
    write(&fs::canonicalize(&path).unwrap_or(path), &serde_json::to_vec_pretty(&root)?)
}
/// Whether Claude Code's settings already carry a pebl's hooks (the user said yes before, here or in Settings).
fn installed() -> bool {
    let Some(v) = config().and_then(|p| fs::read(p).ok()).and_then(|b| serde_json::from_slice::<Value>(&b).ok()) else { return false };
    v["hooks"].as_object().is_some_and(|h| h.values().flat_map(|l| l.as_array().into_iter().flatten()).flat_map(|g| g["hooks"].as_array().into_iter().flatten()).any(ours))
}
/// A hook entry pebl wrote, wherever that pebl was installed.
fn ours(v: &Value) -> bool {
    v["command"].as_str().is_some_and(|s| s.contains("pebl")) && (v["command"].as_str().is_some_and(|s| s.ends_with(SUFFIX)) || v["args"][0] == "--agent-hook")
}
/// On start: keep pebl's hooks current; the first time, only after the user has read what changes and said yes. "Not
/// now" turns Clawd off (Settings can turn him on again, which installs without asking). False if he is off now.
pub(super) fn connect() -> bool {
    if config().is_none() {
        return true;
    }
    if installed() || ask() {
        let _ = install(true);
    } else {
        let _ = toggle(CLAUDE);
    }
    enabled(CLAUDE)
}
/// The one-time question, a standard Windows dialog listing every change.
fn ask() -> bool {
    use windows::Win32::UI::Controls::*;
    use windows::core::PCWSTR;
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (title, main) = (wide("pebl"), wide("Connect pebl to Claude Code?"));
    let status = if git_bash() { "\n\u{2022} Your status line, wrapped so pebl can read how full the context is (it looks the same)" } else { "" };
    let content = wide(&format!(
        "Clawd follows your Claude Code sessions. To do that, pebl adds to ~/.claude/settings.json:\n\n\u{2022} Hooks for Claude Code's events, and a background one that lets you message an idle session\n\u{2022} CLAUDE_CODE_STOP_HOOK_BLOCK_CAP = 1000, so messages sent while Claude works go through{status}\n\nThe file is backed up before every change. Turning Clawd off in Settings removes all of it."
    ));
    let (yes, no) = (wide("Connect"), wide("Not now"));
    let buttons = [TASKDIALOG_BUTTON { nButtonID: 100, pszButtonText: PCWSTR(yes.as_ptr()) }, TASKDIALOG_BUTTON { nButtonID: 101, pszButtonText: PCWSTR(no.as_ptr()) }];
    let config = TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        pszWindowTitle: PCWSTR(title.as_ptr()),
        pszMainInstruction: PCWSTR(main.as_ptr()),
        pszContent: PCWSTR(content.as_ptr()),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        nDefaultButton: 100,
        ..Default::default()
    };
    let mut pressed = 0;
    // SAFETY: every string and the button array outlive the call.
    unsafe { TaskDialogIndirect(&config, Some(&mut pressed), None, None) }.is_ok() && pressed == 100
}
/// A Settings toggle.
pub fn toggle(n: usize) -> io::Result<()> {
    let f = flags().load(Relaxed) ^ (1 << (n - CLAUDE));
    if n == CLAUDE {
        install(f & 1 != 0)?;
    }
    write(&prefs(), &serde_json::to_vec(&f)?)?;
    flags().store(f, Relaxed);
    Ok(())
}
#[test]
fn reversible() {
    let mut v = json!({"other":3,"hooks":{"Stop":[{"hooks":[{"command":"custom"}]}]}});
    let before = v.clone();
    merge(&mut v, true, "C:/pebl.exe", true).unwrap();
    let once = v.clone();
    merge(&mut v, true, "C:/pebl.exe", true).unwrap();
    assert_eq!(once, v);
    // A pebl that moved replaces its old hooks instead of adding more.
    merge(&mut v, true, "D:/apps/pebl/pebl.exe", true).unwrap();
    assert_eq!(v["hooks"]["Stop"].as_array().unwrap().len(), 2);
    merge(&mut v, false, "C:/pebl.exe", true).unwrap();
    assert_eq!(before, v);
    // The user's status line is wrapped, then given back exactly.
    let mut v = json!({"statusLine":{"type":"command","command":"bash ~/.claude/line.sh","padding":1}});
    merge(&mut v, true, "C:/pebl.exe", true).unwrap();
    assert_eq!(v["statusLine"]["command"], "\"C:/pebl.exe\" --agent-status pipe | bash ~/.claude/line.sh");
    merge(&mut v, true, "D:/pebl/pebl.exe", true).unwrap();
    assert_eq!(v["statusLine"]["command"], "\"D:/pebl/pebl.exe\" --agent-status pipe | bash ~/.claude/line.sh");
    merge(&mut v, false, "D:/pebl/pebl.exe", true).unwrap();
    assert_eq!(v, json!({"statusLine":{"type":"command","command":"bash ~/.claude/line.sh","padding":1}}));
    // No Git Bash: a status line is left alone, and one wrapped before is given back.
    let theirs = json!({"type":"command","command":"line.ps1"});
    let mut v = json!({"statusLine":theirs});
    merge(&mut v, true, "C:/pebl.exe", true).unwrap();
    assert_ne!(v["statusLine"], theirs);
    merge(&mut v, true, "C:/pebl.exe", false).unwrap();
    assert_eq!(v["statusLine"], theirs);
    let mut empty = json!({});
    merge(&mut empty, true, "C:/pebl.exe", true).unwrap();
    merge(&mut empty, false, "C:/pebl.exe", true).unwrap();
    assert_eq!(empty, json!({}));
}
