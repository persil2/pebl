use super::*;
#[test]
fn round_trip() {
    use crate::search::{
        proto::frame,
        win::pipe::Pipe,
    };
    let (prefix, sid) = bridge::address().unwrap();
    let name = format!("{prefix}-test-{}", std::process::id());
    let server = Pipe::server(&name, &sid).unwrap();
    let thread = std::thread::spawn(move || {
        let server = server.listen().unwrap();
        assert!(server.same());
        let send: Sink = Arc::new(|e| {
            if let Event::Signal(v, Some(token)) = e {
                assert_eq!(v["session_id"], "test-session");
                token.reply.send(bridge::decision(false)).unwrap();
            }
        });
        bridge::serve(&server.pipe, &send).unwrap();
    });
    let client = Pipe::client(&name).unwrap();
    assert_eq!(client.server_process(), Some(std::process::id()));
    let v = json!({"hook_event_name":"PermissionRequest","session_id":"test-session","tool_name":"Bash","tool_input":{"command":"echo synthetic"}});
    assert!(client.write_all(&frame(0, &serde_json::to_vec(&v).unwrap())));
    let (_, b) = client.read_frame(4096).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&b).unwrap(),
        bridge::decision(false)
    );
    client.write_all(&[1]);
    thread.join().unwrap()
}
/// Every slot taken at once, again and again: each hook is answered, each slot comes back.
#[test]
fn one_listener_serves_every_slot() {
    use crate::search::{proto::frame, win::pipe::Pipe};
    let (prefix, sid) = bridge::address().unwrap();
    let base = format!("{prefix}-slots-{}", std::process::id());
    let name = base.clone();
    std::thread::spawn(move || bridge::listen(&name, &sid, Arc::new(|_| {})));
    let hello = frame(0, br#"{"hook_event_name":"PostToolUse","session_id":"s"}"#);
    for _ in 0..20 {
        let all: Vec<_> = (0..bridge::SLOTS)
            .map(|i| {
                let begun = std::time::Instant::now();
                loop {
                    match Pipe::client(&format!("{base}-{i}")) {
                        Ok(link) => break link,
                        Err(e) => assert!(begun.elapsed().as_secs() < 10, "slot {i} never came back: {e}"),
                    }
                    std::thread::yield_now();
                }
            })
            .collect();
        // One that leaves without a word does not cost its slot.
        for link in &all[1..] {
            assert!(link.write_all(&hello));
            assert_eq!(link.read_frame(4096), Some((0, vec![])));
            assert!(link.write_all(&[1]));
        }
    }
}
/// A question's one answer goes by itself, also when the panel closes first; each question of several in turn; never to
/// another request.
#[test]
fn a_pick_is_sent() {
    let ask = |id: u64, multi: bool| {
        let (mut q, rx) = request(id);
        q.tool = "AskUserQuestion".into();
        let o = json!([{"label":"A"},{"label":"B"}]);
        q.input = json!({"questions":[{"question":"One?","options":o,"multiSelect":multi},{"question":"Two?","options":o}]});
        (q, rx)
    };
    let mut a = mock();
    let (q, rx) = ask(70, false);
    a.items[0].queue.push(q);
    a.act(Action::Option(1));
    a.sending = Some((0., 70, 0));
    a.send_pick();
    assert_eq!(a.items[0].queue[0].index, 1, "on to the second question");
    assert!(rx.try_recv().is_err());
    a.act(Action::Option(0));
    a.sending = Some((0., 71, 1));
    a.send_pick();
    assert!(rx.try_recv().is_err(), "another request's");
    a.sending = Some((0., 70, 1));
    a.close();
    let v = rx.try_recv().unwrap();
    assert_eq!(v["hookSpecificOutput"]["decision"]["updatedInput"]["answers"], json!({"One?":"B","Two?":"A"}));
    assert!(a.items[0].queue.is_empty() && a.sending.is_none());
}
/// A message sent to a waiter that dies without taking it comes back, whole, ahead of what was typed since.
#[test]
fn an_undelivered_message_comes_back() {
    use crate::search::{proto::frame, win::pipe::Pipe};
    let (prefix, sid) = bridge::address().unwrap();
    let name = format!("{prefix}-lost-{}", std::process::id());
    let server = Pipe::server(&name, &sid).unwrap();
    let client = Pipe::client(&name).unwrap();
    let v = json!({"hook_event_name":"Wait","session_id":"s1"});
    assert!(client.write_all(&frame(0, &serde_json::to_vec(&v).unwrap())));
    let client = std::sync::Mutex::new(Some(client));
    let (tx, rx) = std::sync::mpsc::channel();
    let send: Sink = Arc::new(move |e| match e {
        Event::Signal(_, Some(token)) => {
            client.lock().unwrap().take();
            token.reply.send(json!(note("one\n\ntwo"))).unwrap();
        }
        Event::Lost(id, text) => tx.send((id, text)).unwrap(),
        _ => {}
    });
    bridge::serve(&server, &send);
    let (id, text) = rx.try_recv().unwrap();
    assert_eq!((id.as_str(), text.as_str()), ("s1", "one\n\ntwo"));
    let mut a = Companions::empty(Default::default(), Arc::new(|_| {}));
    a.items.push(Session::new("s1".into(), "C:/demo".into()));
    a.items[0].draft = "three".into();
    a.event(Event::Lost(id, text));
    assert_eq!((a.items[0].draft.as_str(), a.items[0].status), ("one\n\ntwo\n\nthree", "Idle"));
}
#[test]
fn model_names() {
    for (id, name) in [
        ("claude-opus-5-6", "Opus 5.6"), ("claude-opus-5-6[1m]", "Opus 5.6"), ("claude-fable-5", "Fable 5"), ("claude-haiku-4-5-20251001", "Haiku 4.5"),
        ("claude-3-5-sonnet-20241022", "Sonnet 3.5"), ("us.anthropic.claude-opus-4-6-v1:0", "Opus 4.6"), ("claude-sonnet-4-5@20250929", "Sonnet 4.5"),
        ("my-gateway-model", "my-gateway-model"), ("claude-", "claude-"), ("", ""),
    ] {
        assert_eq!(model_name(id), name, "{id}");
    }
}
/// The header's model and effort: from hooks, a status line's word first, never a subagent's.
#[test]
fn model_and_effort_followed() {
    let raw = |v: Value| bridge::engine(&v);
    assert_eq!(raw(json!({"model":"claude-opus-5-6","effort":{"level":"high"}})), (Some("claude-opus-5-6".into()), Some("high".into())));
    assert_eq!(raw(json!({"model":"claude-haiku-5-5","effort":{"level":"low"},"agent_id":"a1"})), (None, None));
    assert_eq!(raw(json!({"effort":"odd","model":{"id":"x"}})), (None, None));
    let mut a = Companions::empty(Default::default(), Arc::new(|_| {}));
    let mut tell = |name: &str, model: Value, effort: Value| {
        a.event(Event::Signal(json!({"session_id":"s1","cwd":"C:/demo","hook_event_name":name,"model":model,"effort":effort}), None));
        a.items[0].engine()
    };
    // A smaller window than the usual 1M counts for what it is.
    let mut b = Companions::empty(Default::default(), Arc::new(|_| {}));
    b.event(Event::Signal(json!({"session_id":"s1","hook_event_name":"Stop","tokens":50_000,"size":200_000}), None));
    assert_eq!(b.items[0].context, Some((25., false)));
    // The app: hooks only.
    assert_eq!(tell("SessionStart", Value::Null, Value::Null), "");
    assert_eq!(tell("PreToolUse", json!("claude-opus-5-6"), json!("high")), "Opus 5.6 · high");
    assert_eq!(tell("UserPromptSubmit", Value::Null, Value::Null), "Opus 5.6 · high");
    assert_eq!(tell("PostToolUse", Value::Null, Value::Null), "Opus 5.6 · high", "a subagent's call");
    assert_eq!(tell("SessionStart", json!("claude-opus-5-6"), Value::Null), "Opus 5.6 · high");
    assert_eq!(tell("PostToolUse", json!("claude-haiku-4-5"), Value::Null), "Haiku 4.5", "no effort levels");
    // A terminal: the status line, over a skill's own level.
    assert_eq!(tell("Status", json!("claude-opus-5-6[1m]"), json!("medium")), "Opus 5.6 · medium");
    assert_eq!(tell("PreToolUse", json!("claude-opus-5-6"), json!("max")), "Opus 5.6 · medium");
    assert_eq!(tell("Status", json!("claude-haiku-4-5"), Value::Null), "Haiku 4.5");
    // Resumed without one.
    tell("SessionStart", Value::Null, Value::Null);
    assert_eq!(tell("PreToolUse", json!("claude-opus-5-6"), json!("max")), "Opus 5.6 · max");
}
#[test]
fn no_command_line_ids() {
    assert!(valid("01958e01-8812-47a3-aa02-1edd27fdae28"));
    for s in ["", "--help", "file/a", "one two", "name\n"] {
        assert!(!valid(s))
    }
}
#[test]
fn approval_contract() {
    for yes in [true, false] {
        let result = bridge::decision(yes);
        assert_eq!(
            result["hookSpecificOutput"]["decision"],
            json!({"behavior":if yes{"allow"}else{"deny"}})
        )
    }
}
fn request(id: u64) -> (Request, std::sync::mpsc::Receiver<Value>) {
    let (reply, rx) = std::sync::mpsc::channel();
    (
        Request {
            token: Some(Pending {
                id,
                reply,
            }),
            tool: "Bash".into(),
            input: json!({"command":"cargo build --release","description":"Build the release exe"}),
            ..Default::default()
        },
        rx,
    )
}
#[test]
fn an_edit_shows_its_change() {
    let mut q = request(1).0;
    q.tool = "Edit".into();
    q.input = json!({"file_path":"C:/a/b.rs","old_string":"one\ntwo","new_string":"three"});
    assert_eq!(view::ask(&q), ("Edit b.rs?".into(), "C:/a/b.rs\n\u{2212} one\n\u{2212} two\n+ three".into()));
    q.input = json!({"file_path":"b.rs","content":"x".repeat(9000)});
    assert!(view::ask(&q).1.ends_with("Cut here: read the rest in chat"));
}
#[test]
fn interactive_questions() {
    let mut q = request(10).0;
    q.tool = "AskUserQuestion".into();
    q.input = json!({"questions":[{"question":"Which?","id":"a"},{"question":"Why?","id":"b"}]});
    assert!(q.submit().is_none());
    q.chosen = vec!["One".into(), "Two".into()];
    assert!(q.submit().is_none());
    q.answer = "Both".into();
    let value = q.submit().unwrap();
    assert_eq!(
        value["hookSpecificOutput"]["decision"]["updatedInput"]["answers"],
        json!({"Which?":"One, Two","Why?":"Both"})
    );
}
fn mock() -> Companions {
    let mut a = Companions::empty(HWND::default(), Arc::new(|_| {}));
    for name in ["win-island", "portfolio", "dashboard"] {
        a.items.push(Session::new(
            format!("test-{name}"),
            format!("C:/work/{name}"),
        ));
    }
    a.pick(0);
    a
}
#[test]
fn stale_and_concurrent() {
    let mut a = mock();
    a.items[0].draft = "keep".into();
    let (q, rx) = request(1);
    a.items[1].queue.push(q);
    let (q, other) = request(2);
    a.items[2].queue.push(q);
    assert_eq!(a.top(), Some(2));
    assert_eq!(a.index(), Some(0));
    a.event(Event::Expire(1));
    assert!(rx.recv().is_err());
    assert!(other.try_recv().is_err());
    assert!(a.items[1].queue.is_empty() && a.items[2].queue.len() == 1);
    a.pick(2);
    assert_eq!(a.ticket(), 2);
    a.act(Action::Reply(-1));
    assert_eq!(other.recv().unwrap(), bridge::decision(false));
    assert_eq!(a.items[0].draft, "keep");
    assert!(a.items.iter().all(|s| s.queue.is_empty()));
}
#[test]
fn idle_waiter() {
    let mut a = mock();
    let id = a.items[0].id.clone();
    let wait = |a: &mut Companions, n| {
        let (tx, rx) = std::sync::mpsc::channel();
        a.items[0].status = "Done";
        a.event(Event::Signal(json!({"session_id": id, "hook_event_name": "Wait"}), Some(Pending { id: n, reply: tx })));
        rx
    };
    // A message wakes the idle session.
    let rx = wait(&mut a, 1);
    a.items[0].draft = "now add tests".into();
    a.submit_prompt();
    assert!(rx.recv().unwrap().as_str().unwrap().ends_with("now add tests"));
    assert!(a.items[0].hold.is_none() && a.items[0].busy());
    // A newer waiter replaces the old one, which exits quietly.
    let old = wait(&mut a, 2);
    let _new = wait(&mut a, 3);
    assert!(old.recv().is_err());
    // Started with the session, and the session announcing itself after: it stays.
    let _start = wait(&mut a, 5);
    a.event(Event::Signal(json!({"session_id": id, "hook_event_name": "SessionStart"}), None));
    assert!(a.items[0].hold.is_some());
    // Typed in Claude Code itself: the waiter lets go.
    a.event(Event::Signal(json!({"session_id": id, "hook_event_name": "UserPromptSubmit"}), None));
    assert!(a.items[0].hold.is_none());
    // Its hook process gone: nothing waits any more.
    let _rx = wait(&mut a, 4);
    a.event(Event::Expire(4));
    assert!(a.items[0].hold.is_none());
}
#[test]
fn handoff_on_stop() {
    let mut a = mock();
    a.items[0].status = "Working";
    a.items[0].draft = "also run the tests".into();
    a.submit_prompt();
    assert_eq!(a.items[0].outbox, "also run the tests");
    assert!(a.items[0].draft.is_empty());
    let stop = |a: &mut Companions| {
        let (tx, rx) = std::sync::mpsc::channel();
        a.event(Event::Signal(json!({"session_id":"test-win-island","hook_event_name":"Stop"}), Some(Pending { id: 9, reply: tx })));
        rx.recv().unwrap()
    };
    let reply = stop(&mut a);
    assert_eq!(reply["decision"], "block");
    assert!(reply["reason"].as_str().unwrap().ends_with("also run the tests"));
    assert!(a.items[0].outbox.is_empty());
    assert_eq!(stop(&mut a), Value::Null);
    assert_eq!(a.items[0].status, "Done");
}
#[test]
#[ignore]
fn preview() {
    use windows::{Win32::UI::WindowsAndMessaging::*, core::w};
    use super::super::island::sweep::Canvas;
    use windows::Win32::Graphics::Direct2D::Common::*;
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP,
            w!("STATIC"),
            w!("sim"),
            WS_POPUP,
            0,
            0,
            740,
            432,
            None,
            None,
            None,
            None,
        )
        .unwrap()
    };
    let mut g = Gfx::new(hwnd).unwrap();
    g.resize((740, 432), 1.).unwrap();
    let canvas = Canvas::new(&g, Rect::new(0., 0., 740., 432.), D2D_SIZE_U { width: 740, height: 432 }, 1.);
    let mut island = super::super::island::Island::new(&g, "#8ab4f8", Some(18.), false).unwrap();
    island.agents = mock();
    for s in &mut island.agents.items {
        s.context = Some((37., true));
        (s.model, s.effort) = ("claude-opus-5-6[1m]".into(), "medium".into());
    }
    island.agents.close();
    island.style(1000.);
    island.agent_frame(&g, 1000.);
    for (name, now) in [
        ("companions", 2500.),
        ("enter", 2600.),
        ("growing", 2800.),
        ("sessions", 4300.),
        ("hello", 4350.),
        ("focused", 4900.),
        ("request", 5650.),
        ("settled", 6900.),
        ("working", 8000.),
        ("in_app", 9000.),
        ("question", 10000.),
        ("question_settled", 11500.),
        ("question_scrolled", 12500.),
        ("busy", 14000.),
        ("compacting", 16000.),
        ("reply", 18000.),
        ("reply_open", 19000.),
        ("reply_scrolled", 19700.),
        ("copied", 19900.),
        ("files", 21000.),
        ("others", 21500.),
        ("agents", 22000.),
        ("agents_idle", 23000.),
        ("always", 24000.),
        ("plan", 26000.),
    ] {
        if name == "enter" {
            let r = island.island_rect(2500.);
            assert!(r.w > 170., "{}", r.w);
            island.open_agents(2500.);
            assert_eq!(island.agents.index(), Some(2));
            island.set_hover(&g, true, 2500.);
            island.agent_frame(&g, 2500.);
        }
        if name == "sessions" {
            // He moves in the open panel too (the open island once froze him).
            island.agents.items[2].status = "Working";
            island.agents.dirty = true;
            island.agent_frame(&g, 4000.);
            let before = island.agents.scene.frame;
            island.agent_frame(&g, 4000. + 2. * pet::FRAME_MS);
            assert_ne!(before, island.agents.scene.frame);
            island.agents.items[2].status = "Idle";
            island.agents.dirty = true;
        }
        if name == "hello" {
            // Clicked, he waves back.
            use super::super::Input;
            island.agents.input(Input::Down(60., 90.), 60., 90., 4310.);
            island.agents.input(Input::Up(60., 90.), 60., 90., 4320.);
            assert_eq!(island.agents.scene.pose.0, "Hello");
        }
        if name == "focused" {
            use super::super::Input;
            let a = &mut island.agents;
            a.input(Input::Down(65., 158.), 65., 158., 4400.);
            a.input(Input::Up(65., 158.), 65., 158., 4405.);
            assert!(a.focused());
            for unit in "Check the latest build".encode_utf16() {
                a.input(Input::Char(unit), 0., 0., 4500.)
            }
            a.input(Input::Key(37, false), 0., 0., 4501.);
            a.input(Input::Key(39, false), 0., 0., 4502.);
            assert_eq!(a.items[2].draft, "Check the latest build");
        }
        if name == "working" {
            // Working, nothing typed: the send button becomes Stop.
            let s = &mut island.agents.items[2];
            s.queue.clear();
            s.draft.clear();
            s.status = "Working";
            s.tool = "Bash".into();
            island.agents.dirty = true;
        }
        if name == "in_app" {
            // A prompt only the app shows: no buttons pebl can't honour, the way to the app instead.
            let s = &mut island.agents.items[2];
            s.in_app = true;
            s.tool = "mcp__computer-use__request_access".into();
            island.agents.dirty = true;
        }
        if name == "question" {
            // A long question wraps between words; scrolling reads on through it, then the options.
            let mut q = request(34).0;
            q.tool = "AskUserQuestion".into();
            q.input = json!({"questions":[{"question":"The island already shows the session list, the context ring and the message field. Should the paper planes stay on the pill while subagents run, or only appear in the open panel where there is more room to read them?","options":[{"label":"Keep them on the pill","description":"Always visible, a little busier"},{"label":"Only in the panel","description":"Quiet pill, and more room to read each of them properly while several agents are at work in the background"},{"label":"Both, but slower on the pill"},{"label":"Neither"}]}]});
            island.agents.items[2].queue.clear();
            island.agents.items[2].queue.push(q);
            island.agents.dirty = true;
        }
        if name == "question_scrolled" {
            island.agents.scroll = 2;
            island.agents.dirty = true;
        }
        if matches!(name, "busy" | "compacting" | "reply" | "files" | "others" | "agents" | "agents_idle" | "always" | "plan") {
            let s = &mut island.agents.items[2];
            s.queue.clear();
            (s.in_app, s.turn, s.notice) = (false, Some(Instant::now() - Duration::from_secs(250)), String::new());
            (s.tool, s.about) = ("Edit".into(), "island.rs".into());
            s.status = match name { "busy" | "agents" => "Working", "compacting" => "Compacting", _ => "Done" };
            (s.at, s.took) = (Instant::now(), Some(Duration::from_secs(750)));
            if name == "reply" {
                s.reply = "**Fixed the timer.** It now survives a restart.\n\n- `island.rs` saves the end time before pebl restarts\n- The countdown picks it up again when the pill comes back, also after a change of theme or high contrast\n- 148 tests pass\n\nNot checked: a restart in the last second.\nShould I build and install it?".into();
            }
            island.agents.scroll = 0;
            s.files = ["C:/work/dashboard/src/island.rs", "C:/work/dashboard/src/countdown.rs", "C:/work/dashboard/README.md", "C:/work/dashboard/tests/timer.rs", "C:/work/dashboard/Cargo.toml"].map(String::from).to_vec();
            s.outbox = if matches!(name, "busy" | "agents") { "also run the tests, and tell me if any of them got slower than before".into() } else { String::new() };
            s.agents.clear();
            if name.starts_with("agents") {
                s.tool = "Agent".into();
                for (n, name) in ["Review the timer code", "Look for slow frames", "Check the docs"].into_iter().enumerate() {
                    s.agents.push(Agent { id: n.to_string(), call: String::new(), name: name.into() });
                }
                s.status = if name == "agents" { "Working" } else { "Idle" };
            }
            island.agents.listing = match name { "files" => Some(Action::Files), "others" => Some(Action::Others), _ => None };
            island.agents.unfolded = false;
            let mut q = request(if name == "plan" { 41 } else { 40 }).0;
            if name == "always" {
                q.rules = json!([{"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"cargo build:*"}],"behavior":"allow","destination":"localSettings"}]);
                s.queue.push(q);
            } else if name == "plan" {
                q.tool = "ExitPlanMode".into();
                q.input = json!({"plan":"# Keep the timer through a restart\n\n## Steps\n- Save the end time in `prefs.json` just before pebl restarts itself\n- Read it back on start and carry on counting, or ring at once if it ended meanwhile\n- Delete it when the timer is cancelled\n\n## Tests\n- One unit test for each case\n- Look at the pill in the running app\n\n## Risks\n- A clock change while restarting"});
                s.queue.push(q);
            }
            island.agents.dirty = true;
        }
        if name == "reply_open" {
            use super::super::Input;
            let r = island.agents.scene.inset.unwrap();
            let (x, y) = (r.x + 30., r.y + 10.);
            island.agents.input(Input::Down(x, y), x, y, 18290.);
            island.agents.input(Input::Up(x, y), x, y, 18300.);
            assert!(island.agents.unfolded);
            island.agent_frame(&g, 18300.);
        }
        if name == "copied" {
            island.agents.scene.flash.snap(1.);
            island.agents.dirty = true;
        }
        if name == "reply_scrolled" {
            island.agents.scroll = 3;
            island.agents.dirty = true;
        }
        if name == "request" {
            island.agents.items[2].queue.push(request(33).0);
            island.agents.dirty = true;
            // While the old goes and the new is not there yet, a click finds nothing to answer.
            island.agent_frame(&g, now - 60.);
            assert!(island.agents.scene.swap.is_some());
            island.agents.input(super::super::Input::Move(300., 130.), 300., 130., now - 50.);
            assert_eq!(island.agents.hover, None);
            island.agent_frame(&g, now + 40.);
            assert!(island.agents.scene.swap.is_none());
        }
        if name == "working" {
            // Pointed at, he shows the model; another session needs the user.
            island.agents.input(super::super::Input::Move(60., 90.), 60., 90., now - 400.);
            island.agents.items[0].in_app = true;
        }
        if name == "in_app" {
            island.agents.input(super::super::Input::Leave, 0., 0., now - 400.);
        }
        island.agent_frame(&g, now);
        // What the column shows changed in place: look once the new has settled.
        let mut now = now;
        if island.agents.scene.swap.is_some() {
            island.agent_frame(&g, now + 95.);
            now += 700.;
            island.agent_frame(&g, now);
        }
        // The app repaints only this far down: all of the glass must be in it (a tall question once was not).
        let glass = island.island_rect(now);
        assert!(island.paint_height(now) >= glass.y + glass.h, "{name}: {} < {}", island.paint_height(now), glass.y + glass.h);
        canvas.draw(0x282b35, |dc| {
            unsafe { dc.SetTransform(&gfx::d2d(gfx::translate(0., 0.))) };
            island.paint(&g, dc, Rect::new(0., 0., 740., 432.), now);
        });
        canvas.save(format!("{}/{name}.png", std::env::var("PEBL_SHOT_DIR").unwrap()));
    }
    // Ten tool changes a second: the words and his pose stay readable.
    let a = &mut island.agents;
    a.items[2].queue.clear();
    a.items[2].agents.clear();
    a.items[2].status = "Working";
    a.dirty = true;
    let (mut words, mut poses) = (vec![], vec![]);
    for n in 0..100 {
        let now = 40_000. + n as f64 * 100.;
        let s = &mut island.agents.items[2];
        (s.tool, s.about) = ([("Edit", "a.rs"), ("Bash", "Build it"), ("WebFetch", "docs.rs"), ("Read", "b.rs")][n % 4].0.into(), format!("{n}"));
        island.agents.dirty = true;
        island.agent_frame(&g, now);
        words.push(island.agents.scene.said.clone());
        poses.push(island.agents.scene.pose.0);
    }
    let turns = |same: &dyn Fn(usize) -> bool| (1..100).filter(|&n| !same(n)).count();
    let (w, p) = (turns(&|n| words[n] == words[n - 1]), turns(&|n| poses[n] == poses[n - 1]));
    assert!((2..=6).contains(&w) && p <= 6, "words changed {w} times in 10 s, his pose {p}");
}
/// Every pose, ten frames each, on the pill's black: `PEBL_SHOT_DIR`/clawd_100.png as a 100 % display shows it (check that
/// one: detail can break up there), clawd_150.png, and clawd.png at 300 %.
#[test]
#[ignore]
fn clawd_sheet() {
    for (scale, name) in [(1.0, "clawd_100"), (1.5, "clawd_150"), (3.0, "clawd")] {
        sheet(scale, name);
    }
}
fn sheet(s: f32, name: &str) {
    use super::super::island::sweep::Canvas;
    use windows::Win32::Graphics::Direct2D::Common::*;
    use windows::{Win32::UI::WindowsAndMessaging::*, core::w};
    const STATES: [&str; 15] = ["Coffee", "Compacting", "Hello", "Idle", "Thinking", "Working", "Editing", "Web", "Agents", "Searching", "Question", "Permission", "Done", "Tool failed", "Awake"];
    let (cw, ch) = (50.0f32, 36.0f32);
    let (w, h) = ((cw * 10. * s) as u32, (ch * STATES.len() as f32 * s) as u32);
    let hwnd = unsafe { CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP, w!("STATIC"), w!("sim"), WS_POPUP, 0, 0, 64, 64, None, None, None, None).unwrap() };
    let mut g = Gfx::new(hwnd).unwrap();
    g.resize((64, 64), 1.).unwrap();
    let canvas = Canvas::new(&g, Rect::new(0., 0., 64., 64.), D2D_SIZE_U { width: w, height: h }, s);
    canvas.draw(0x202020, |dc| unsafe {
        let b = dc.CreateSolidColorBrush(&gfx::rgb(0, 1.), None).unwrap();
        for (row, state) in STATES.iter().enumerate() {
            for f in 0..10 {
                let (x, y) = (f as f32 * cw, row as f32 * ch);
                b.SetColor(&gfx::rgb(0x000000, 1.));
                dc.FillRoundedRectangle(&gfx::rounded(x + 2., y + 2., cw - 4., ch - 4., 16., 16.), &b);
                let u = pet::unit(s);
                // His coffee is a long scene.
                let f = if *state == "Coffee" { f * 4 + 1 } else { f };
                pet::draw(&dc, &b, state, f, x + cw / 2. - 2., y + ch / 2. + 5. * u, u, s, 1., false);
            }
        }
    });
    canvas.save(format!("{}/{name}.png", std::env::var("PEBL_SHOT_DIR").unwrap()));
}
#[test]
fn answered_elsewhere() {
    let mut a = mock();
    let id = a.items[0].id.clone();
    let signal = |a: &mut Companions, name: &str, call: Option<&str>, pending| {
        a.event(Event::Signal(json!({"session_id": id, "hook_event_name": name, "tool_name": "Bash", "tool_use_id": call}), pending))
    };
    signal(&mut a, "PreToolUse", Some("t1"), None);
    let (tx, rx) = std::sync::mpsc::channel();
    signal(&mut a, "PermissionRequest", None, Some(Pending { id: 1, reply: tx }));
    assert_eq!(a.items[0].queue.len(), 1);
    // Another call ending leaves it; its own call ending (allowed in Claude Code) clears it.
    signal(&mut a, "PostToolUse", Some("t0"), None);
    assert_eq!(a.items[0].queue.len(), 1);
    signal(&mut a, "PostToolUse", Some("t1"), None);
    assert!(a.items[0].queue.is_empty() && rx.recv().is_err());
    // Denied there instead: gone when Claude stops.
    signal(&mut a, "PreToolUse", Some("t2"), None);
    let (tx, _rx) = std::sync::mpsc::channel();
    signal(&mut a, "PermissionRequest", None, Some(Pending { id: 2, reply: tx }));
    let (tx, _stop) = std::sync::mpsc::channel();
    signal(&mut a, "Stop", None, Some(Pending { id: 3, reply: tx }));
    assert!(a.items[0].queue.is_empty());
}
#[test]
fn failure_named() {
    let mut a = mock();
    let id = a.items[0].id.clone();
    a.event(Event::Signal(json!({"session_id": id, "hook_event_name": "StopFailure", "failure": "limit"}), None));
    assert_eq!(super::view::describe(&a.items[0]).0, "Usage limit reached");
    a.items[0].status = "Working";
    a.pick(0);
    a.act(Action::Stop);
    // Shown stopped at once; the send button is back (a message now waits for the turn to end).
    assert_eq!(super::view::describe(&a.items[0]).0, "Stopped");
    a.event(Event::Signal(json!({"session_id": id, "hook_event_name": "PostToolUse"}), None));
    assert_eq!(super::view::describe(&a.items[0]).0, "Stopped");
    let (tx, _rx) = std::sync::mpsc::channel();
    a.event(Event::Signal(json!({"session_id": id, "hook_event_name": "Stop"}), Some(Pending { id: 9, reply: tx })));
    assert!(!a.items[0].stopping);
}
#[test]
fn waits_in_app() {
    let mut a = mock();
    let id = a.items[0].id.clone();
    a.items[0].status = "Working";
    a.event(Event::Signal(json!({"session_id": id, "hook_event_name": "Notification", "notification_type": "elicitation_dialog"}), None));
    assert_eq!(super::view::describe(&a.items[0]).0, "Needs you in Claude Code");
    // The session moving on clears it; an idle reminder never sets it.
    a.event(Event::Signal(json!({"session_id": id, "hook_event_name": "PostToolUse", "tool_use_id": "t"}), None));
    assert!(!a.items[0].in_app);
    a.event(Event::Signal(json!({"session_id": id, "hook_event_name": "Notification", "notification_type": "idle_prompt"}), None));
    assert!(!a.items[0].in_app);
    // A tool that asks in the app, still running past ASKING_MS: waiting on the user; done, not.
    a.event(Event::Signal(json!({"session_id": id, "hook_event_name": "PreToolUse", "tool_name": "mcp__computer-use__request_access", "tool_use_id": "r"}), None));
    assert!(!a.items[0].waiting_in_app());
    a.items[0].calls[0].at -= std::time::Duration::from_secs(3);
    assert_eq!(super::view::describe(&a.items[0]).0, "Needs you in Claude Code");
    a.event(Event::Signal(json!({"session_id": id, "hook_event_name": "PostToolUse", "tool_use_id": "r"}), None));
    assert!(!a.items[0].waiting_in_app());
    // Its approval goes to the app: answered "no word" at once, no buttons, the app named as waiting.
    let (tx, rx) = std::sync::mpsc::channel();
    a.event(Event::Signal(json!({"session_id": id, "hook_event_name": "PermissionRequest", "tool_name": "mcp__computer-use__request_access"}), Some(Pending { id: 7, reply: tx })));
    assert_eq!(rx.recv().unwrap(), Value::Null);
    assert!(a.items[0].queue.is_empty() && a.items[0].waiting_in_app());
}

#[test]
fn nested_calls_keep_him_working() {
    let mut a = mock();
    let send = |a: &mut Companions, name: &str, tool: &str, call: &str| a.event(Event::Signal(json!({"session_id": "test-nested", "hook_event_name": name, "tool_name": tool, "tool_use_id": call}), None));
    let pose = |a: &Companions| a.items.iter().find(|s| s.id == "test-nested").unwrap().pose();
    send(&mut a, "PreToolUse", "REPL", "outer");
    send(&mut a, "PreToolUse", "Edit", "inner");
    assert_eq!(pose(&a), "Editing");
    send(&mut a, "PostToolUse", "Edit", "inner");
    assert_eq!(pose(&a), "Working");
    send(&mut a, "PostToolUse", "REPL", "outer");
    // A moment between two calls is not yet thinking.
    assert_eq!(pose(&a), "Working");
    a.items.iter_mut().find(|s| s.id == "test-nested").unwrap().at -= Duration::from_secs(3);
    assert_eq!(pose(&a), "Thinking");
}
#[test]
fn busy_scenes_hold() {
    use super::view::held;
    assert_eq!(held(("Working", 0.), "Thinking", 100.), Some(2000.));
    assert_eq!(held(("Working", 0.), "Thinking", 2100.), None);
    for urgent in ["Question", "Permission", "Done", "Error", "Idle", ""] {
        assert_eq!(held(("Working", 0.), urgent, 100.), None, "{urgent}");
    }
    assert_eq!(held(("Idle", 0.), "Working", 100.), None);
    // Greeting back he finishes, unless Claude asks something.
    assert_eq!(held(("Hello", 0.), "Idle", 100.), Some(pet::HELLO_MS));
    assert_eq!(held(("Hello", 0.), "Working", pet::HELLO_MS), None);
    assert_eq!(held(("Hello", 0.), "Permission", 100.), None);
}

#[test]
fn what_a_tool_is_at() {
    let at = |tool: &str, input: Value| bridge::about(&json!({"tool_name": tool, "tool_input": input}));
    assert_eq!(at("Edit", json!({"file_path": "C:\\a\\island.rs", "old_string": "secret"})), "island.rs");
    assert_eq!(at("Bash", json!({"command": "cargo build", "description": "Build the\n exe"})), "Build the exe");
    assert_eq!(at("Bash", json!({"command": "curl -H 'token: x'"})), "", "never the command itself");
    assert_eq!(at("WebFetch", json!({"url": "https://docs.rs/x?key=1", "prompt": "p"})), "docs.rs");
    assert_eq!(at("mcp__a__b", json!({"query": "q"})), "");
}
/// What "always" would allow is said in full, or not offered.
#[test]
fn always_says_what_it_allows() {
    let mut q = request(1).0;
    let mut say = |rules: Value| {
        q.rules = rules;
        view::always(&q)
    };
    let rule = |tool: &str, content: &str, to: &str| json!([{"type":"addRules","rules":[{"toolName":tool,"ruleContent":content}],"behavior":"allow","destination":to}]);
    assert_eq!(say(rule("Bash", "cargo build --release", "localSettings")).unwrap(), "Allow this exact command · always in this project");
    assert_eq!(say(rule("Bash", "cargo build:*", "userSettings")).unwrap(), "Allow cargo build:* · always, everywhere");
    assert_eq!(say(rule("Read", "//c/Git/**", "session")).unwrap(), "Allow reading //c/Git/** · for this session");
    let edits = json!([{"type":"addDirectories","directories":["C:/a"],"destination":"session"},{"type":"setMode","mode":"acceptEdits","destination":"session"}]);
    assert_eq!(say(edits.clone()).unwrap(), "Allow work in C:/a, all edits · for this session");
    for odd in [Value::Null, json!([]), json!([{"type":"setMode","mode":"bypassPermissions","destination":"session"}]), json!([{"type":"removeRules","destination":"session"}])] {
        assert_eq!(say(odd), None);
    }
    q.rules = edits.clone();
    assert_eq!(q.decide(3)["hookSpecificOutput"]["decision"], json!({"behavior":"allow","updatedPermissions":edits}));
    assert_eq!(q.decide(1), bridge::decision(true), "once saves nothing");
}
#[test]
fn a_plan_is_answered() {
    let mut q = request(1).0;
    q.tool = "ExitPlanMode".into();
    q.input = json!({"plan":"# Title\n\n- **One** `x`\n```\ncode\n```","planFilePath":"p.md"});
    assert_eq!(view::ask(&q), ("Approve this plan?".into(), "Title\n\n\u{2022} One x\ncode".into()));
    assert_eq!(q.decide(1)["hookSpecificOutput"]["decision"], json!({"behavior":"allow","updatedInput":q.input}));
    let no = q.decide(-1);
    assert_eq!(no["hookSpecificOutput"]["decision"]["behavior"], "deny");
    assert!(no["hookSpecificOutput"]["decision"]["message"].as_str().unwrap().contains("keep planning"));
}
/// A hook's signal for the first session; with `wait` it keeps a way to be answered.
fn tell(a: &mut Companions, name: &str, more: Value, wait: bool) -> std::sync::mpsc::Receiver<Value> {
    let mut v = json!({"session_id": a.items[0].id, "hook_event_name": name});
    v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    let (tx, rx) = std::sync::mpsc::channel();
    a.event(Event::Signal(v, wait.then_some(Pending { id: 9, reply: tx })));
    rx
}
#[test]
fn turns_are_timed_and_end_with_their_reply() {
    let mut a = mock();
    tell(&mut a, "UserPromptSubmit", json!({}), false);
    *a.items[0].turn.as_mut().unwrap() -= Duration::from_secs(3900);
    // Two calls at once: the one still running is named again.
    tell(&mut a, "PreToolUse", json!({"tool_name":"Bash","tool_use_id":"1","about":"Build"}), false);
    tell(&mut a, "PreToolUse", json!({"tool_name":"Read","tool_use_id":"2","about":"a.rs"}), false);
    tell(&mut a, "PostToolUse", json!({"tool_name":"Read","tool_use_id":"2"}), false);
    assert_eq!(a.items[0].about, "Build");
    // Compacting in mid-turn is not idling, and Claude carries on.
    tell(&mut a, "PreCompact", json!({}), false);
    tell(&mut a, "SessionStart", json!({"source":"compact"}), false);
    assert_eq!(a.items[0].pose(), "Compacting");
    tell(&mut a, "PostCompact", json!({}), false);
    assert_eq!(a.items[0].status, "Thinking");
    a.unfolded = true;
    tell(&mut a, "Stop", json!({"reply":"All **done**"}), true);
    assert!(!a.unfolded, "a new reply starts folded");
    assert_eq!(view::clock(a.items[0].took.unwrap()), " · 1h 5m");
    assert!(a.items[0].replied());
    // Between turns it goes back to idle, and what was typed meanwhile reaches the waiter.
    let rx = tell(&mut a, "Wait", json!({}), true);
    tell(&mut a, "PreCompact", json!({}), false);
    a.items[0].draft = "next".into();
    a.submit_prompt();
    tell(&mut a, "PostCompact", json!({}), false);
    assert!(rx.recv().unwrap().as_str().unwrap().ends_with("next"));
    assert_eq!(a.items[0].status, "Thinking");
    assert!(a.items[0].reply.is_empty());
}

#[test]
fn agents_are_followed() {
    let mut a = mock();
    tell(&mut a, "UserPromptSubmit", json!({}), false);
    for n in ["1", "2"] {
        tell(&mut a, "PreToolUse", json!({"tool_name":"Agent","tool_use_id":n,"about":format!("Job {n}")}), false);
    }
    for n in ["a", "b"] {
        tell(&mut a, "SubagentStart", json!({"agent_id":n,"agent_type":"Explore"}), false);
    }
    assert_eq!(a.items[0].agents.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["Job 1", "Job 2"]);
    for n in ["1", "2"] {
        tell(&mut a, "PostToolUse", json!({"tool_name":"Agent","tool_use_id":n}), false);
    }
    // Claude's turn ends; its agents work on, and leave its reply and its waiter alone.
    tell(&mut a, "Stop", json!({"reply":"Sent two","agents":["a","b"]}), true);
    let _wait = tell(&mut a, "Wait", json!({}), true);
    a.items[0].status = "Idle";
    tell(&mut a, "PreToolUse", json!({"agent_id":"a","tool_name":"Edit","tool_use_id":"3","about":"x.rs"}), false);
    tell(&mut a, "PostToolUse", json!({"agent_id":"a","tool_name":"Edit","tool_use_id":"3","file":"C:/x.rs"}), false);
    let s = &a.items[0];
    assert_eq!((s.pose(), s.files.len()), ("Agents", 1));
    assert!(s.replied() && s.hold.is_some() && s.calls.is_empty());
    tell(&mut a, "SubagentStop", json!({"agent_id":"a"}), false);
    // One lost without a word is gone by the next turn's end.
    tell(&mut a, "Stop", json!({"agents":[]}), true);
    a.items[0].status = "Idle";
    assert!(a.items[0].agents.is_empty());
    assert_eq!(a.items[0].pose(), "Idle");
}
#[test]
fn no_and_why() {
    let mut a = mock();
    let (q, rx) = request(1);
    a.items[0].queue.push(q);
    a.act(Action::Reply(2));
    assert!(rx.try_recv().is_err(), "nothing typed, nothing sent");
    a.items[0].queue[0].answer = "use b.rs".into();
    a.act(Action::Reply(2));
    let d = rx.recv().unwrap()["hookSpecificOutput"]["decision"].clone();
    assert_eq!(d["behavior"], "deny");
    assert!(d["message"].as_str().unwrap().ends_with("use b.rs"));
    // Allowed after all: what was typed stays in the box.
    let (mut q, rx) = request(2);
    q.answer = "then test".into();
    a.items[0].queue.push(q);
    a.act(Action::Reply(1));
    assert_eq!(rx.recv().unwrap(), bridge::decision(true));
    assert_eq!(a.items[0].draft, "then test");
}
#[test]
fn a_queued_message_can_change() {
    let mut a = mock();
    a.items[0].status = "Working";
    a.items[0].draft = "one".into();
    a.submit_prompt();
    a.act(Action::Edit);
    assert_eq!((a.items[0].draft.as_str(), a.items[0].outbox.as_str()), ("one", ""));
    a.submit_prompt();
    a.act(Action::Unqueue);
    assert!(a.items[0].draft.is_empty() && a.items[0].outbox.is_empty());
}
#[test]
fn files_and_coffee() {
    let file = |tool: &str, path: &str| bridge::edited(&json!({"tool_name":tool,"tool_input":{"file_path":path}}));
    assert_eq!(file("Edit", "C:/a.rs"), Some("C:/a.rs".into()));
    assert_eq!(file("Read", "C:/a.rs"), None);
    assert_eq!(file("Write", "C:\\Users\\x\\.claude\\plans\\p.md"), None);
    let mut s = Session::new("s".into(), "C:/x".into());
    s.status = "Working";
    for (secs, coffee) in [(30, false), (122, true), (130, false), (422, true)] {
        s.turn = Some(Instant::now() - Duration::from_secs(secs));
        assert_eq!(s.scene() == "Coffee", coffee, "{secs}");
    }
    s.status = "Done";
    assert_eq!(s.scene(), "Done");
    assert_eq!(view::held(("Coffee", 0.), "Working", 100.), Some(pet::COFFEE_MS));
    assert_eq!(view::held(("Coffee", 0.), "Permission", 100.), None);
}

/// A session whose Claude Code updated itself while running keeps its window.
#[test]
fn an_updated_claude_is_known() {
    for (exe, known) in [("C:/bin/claude.exe", true), ("C:/bin/Claude.exe.old.1798039485382.13556", true), ("C:/bin/claude-helper.exe", false), ("C:/bin/pwsh.exe", false)] {
        assert_eq!(bridge::is_claude(Path::new(exe)), known, "{exe}");
    }
}

/// Closed and opened again, his panel is on the session the user picked, unless another one needs them.
#[test]
fn the_picked_session_is_kept() {
    let mut a = mock();
    let mut reopen = |change: &dyn Fn(&mut Companions)| {
        a.close();
        change(&mut a);
        assert!(a.choose());
        a.items[a.index().unwrap()].project().to_owned()
    };
    assert_eq!(reopen(&|a| a.items[2].status = "Working"), "dashboard");
    assert_eq!(reopen(&|a| { a.pick(0); a.act(Action::Select(1)); a.close() }), "portfolio");
    assert_eq!(reopen(&|_| ()), "portfolio");
    assert_eq!(reopen(&|a| a.items[0].in_app = true), "win-island");
    assert_eq!(reopen(&|a| a.items[0].in_app = false), "portfolio");
    assert_eq!(reopen(&|a| { a.items.remove(1); }), "dashboard");
}

/// Back goes up one level at a time.
#[test]
fn back_is_one_step() {
    let mut a = mock();
    a.items[0].files = vec!["C:/a.rs".into()];
    a.items[0].reply = "One".into();
    a.act(Action::Unfold);
    a.act(Action::Close);
    assert!(a.open() && !a.unfolded);
    for page in [Action::Files, Action::Others] {
        a.act(page);
        assert!(a.paged());
        a.act(Action::Close);
        assert!(a.open() && !a.paged());
    }
    // Another session picked from the page: it is on show, the page gone.
    a.act(Action::Others);
    a.act(Action::Select(1));
    assert!(a.index() == Some(1) && !a.paged());
    a.items.truncate(2);
    a.act(Action::Others);
    a.items.remove(0);
    assert!(!a.paged());
    a.act(Action::Close);
    assert!(!a.open());
}
