//! The resource strip belongs to the focused pane, even in a split or grid.
use super::*;
use crate::{App, Profile};

fn frame(ctx: &Context, app: &mut App, minimized: bool) {
    let mut input = RawInput {
        focused: false,
        ..Default::default()
    };
    input
        .viewports
        .get_mut(&ViewportId::ROOT)
        .unwrap()
        .minimized = Some(minimized);
    let _ = ctx.run(input, |ctx| app.sync_monitoring(ctx));
}

#[test]
fn only_the_focused_strip_samples_and_collapse_keeps_it_visible() {
    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::open(&ctx, Some(dir.path().into()));
    for id in 1..=4 {
        let mut tab = Tab::empty(id, format!("host-{id}"));
        tab.profile = Some(Profile::default());
        tab.monitor = true;
        tab.state = State::Live;
        app.add(tab);
    }
    app.grid = Some([0, 1, 2, 3]);
    app.select(0);
    frame(&ctx, &mut app, false);
    let first = app.tabs[0].monitor_started.unwrap();
    assert!(app.tabs[1..].iter().all(|t| t.monitor_started.is_none()));
    app.collapsed = true;
    frame(&ctx, &mut app, false);
    assert_eq!(app.tabs[0].monitor_started, Some(first));

    let sample = Metrics {
        collector_started: Some(first),
        sampled_at: Some(Instant::now()),
        ..Default::default()
    };
    app.tabs[0].record_metrics(sample.clone());
    assert!(app.tabs[0].fresh_metrics());
    app.select(2);
    frame(&ctx, &mut app, false);
    assert!(!app.tabs[0].fresh_metrics());
    assert!(app.tabs[0].monitor && app.tabs[2].monitor_started.is_some());
    app.tabs[0].record_metrics(sample);
    assert_eq!(app.tabs[0].samples.len(), 1);

    frame(&ctx, &mut app, true);
    assert!(app.tabs.iter().all(|t| t.monitor_started.is_none()));
    frame(&ctx, &mut app, false);
    assert!(app.tabs[2].monitor_started.is_some());
    app.tabs[2].monitor = false;
    frame(&ctx, &mut app, false);
    app.select(0);
    frame(&ctx, &mut app, false);
    let tab = &mut app.tabs[0];
    // A late reply from the old collector can arrive after the new request.
    tab.record_metrics(Metrics {
        collector_started: Some(tab.monitor_started.unwrap() - Duration::from_millis(1)),
        sampled_at: Some(Instant::now()),
        ..Default::default()
    });
    assert_eq!(tab.samples.len(), 1);
    assert!(!tab.fresh_metrics());
    app.select(2);
    frame(&ctx, &mut app, false);
    assert!(!app.tabs[2].monitor && app.tabs.iter().all(|t| t.monitor_started.is_none()));
}

#[test]
fn wait_for_a_live_supported_shell_and_respect_the_profile_default() {
    let mut tab = Tab::empty(1, "test".into());
    tab.monitor = true;
    tab.profile = Some(Profile::default());
    tab.set_monitor_visible(true);
    assert!(tab.monitor_started.is_none());
    tab.state = State::Live;
    tab.files_only = true;
    tab.set_monitor_visible(true);
    assert!(tab.monitor_started.is_none());
    tab.files_only = false;
    tab.monitor = false;
    tab.set_monitor_visible(true);
    assert!(tab.monitor_started.is_none());
    tab.monitor = true;
    tab.set_monitor_visible(true);
    assert!(tab.monitor_started.is_some());
    tab.state = State::Closed;
    tab.set_monitor_visible(true);
    assert!(tab.monitor_started.is_none());
}

#[test]
#[ignore = "requires HOPTERM_TEST_PYTHON with AsyncSSH"]
fn hidden_monitor_sends_no_requests_and_resumes_before_the_next_tick() {
    use std::{
        io::{BufRead, BufReader},
        path::Path,
        process::{Command as Process, Stdio},
        sync::mpsc,
        thread,
    };

    let password = uuid::Uuid::new_v4().to_string();
    let mut server = Process::new(std::env::var_os("HOPTERM_TEST_PYTHON").unwrap())
        .args(["-u", "-W", "ignore"])
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/ssh-smoke.py"))
        .env("HOPTERM_TEST_PASSWORD", &password)
        .env("HOPTERM_TEST_MONITOR_TRACE", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(server.stdout.take().unwrap()).lines();
    let ready: serde_json::Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
    let (tx, trace) = mpsc::channel();
    let reader = thread::spawn(move || {
        for line in lines {
            if tx.send(line.unwrap()).is_err() {
                break;
            }
        }
    });
    let mut p = Profile::default();
    p.address.host = "127.0.0.1".into();
    p.address.user = "mira".into();
    p.address.port = ready["port"].as_u64().unwrap().try_into().unwrap();
    let mut tab = Tab::ssh(
        1,
        p,
        Some(ready["fingerprint"].as_str().unwrap().into()),
        hopterm_ssh::Auth::Password(password),
        None,
        None,
    );
    let ctx = Context::default();
    let start = Instant::now();
    while tab.state != State::Live {
        tab.poll(&ctx);
        tab.set_monitor_visible(false);
        assert!(tab.error.is_none() && start.elapsed() < Duration::from_secs(10));
        thread::sleep(Duration::from_millis(5));
    }
    let quiet = |ms| {
        assert_eq!(
            trace.recv_timeout(Duration::from_millis(ms)),
            Err(mpsc::RecvTimeoutError::Timeout)
        );
    };
    let show = |tab: &mut Tab, expected: &str| {
        let start = Instant::now();
        tab.set_monitor_visible(true);
        let deadline = Duration::from_secs(2);
        assert_eq!(trace.recv_timeout(deadline).unwrap(), "open");
        assert_eq!(trace.recv_timeout(deadline).unwrap(), expected);
        while !tab.fresh_metrics() {
            tab.poll(&ctx);
            assert!(tab.error.is_none() && start.elapsed() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        eprintln!("First monitor sample in {:?}", start.elapsed());
        let m = tab.samples.back().unwrap();
        assert_eq!((m.cpu, m.rx, m.disk), (None, None, Some(40)));
    };
    quiet(250);
    show(&mut tab, "all");
    tab.set_monitor_visible(false);
    quiet(2200);
    show(&mut tab, "all");
    // Revisit the same tab immediately, before the previous channel can
    // complete a round trip to close. Only the new collector may publish.
    tab.set_monitor_visible(false);
    show(&mut tab, "all");
    tab.monitor = false;
    tab.set_monitor_visible(true);
    tab.send(Command::MonitorNetwork(true));
    tab.set_monitor_visible(false);
    tab.set_monitor_visible(true);
    quiet(250);
    tab.monitor = true;
    show(&mut tab, "all-net");
    assert_eq!(tab.samples.len(), 4);
    drop(tab);
    drop(server.stdin.take());
    assert!(server.wait().unwrap().success());
    reader.join().unwrap();
}
