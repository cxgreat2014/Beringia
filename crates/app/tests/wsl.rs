// SPDX-License-Identifier: GPL-2.0-only
//! The WSL backend: beringia's JSON output read into events, and the commands run as processes (on Linux the command
//! itself; on Windows through wsl.exe).
use std::path::PathBuf;
use std::time::{Duration, Instant};

use beringia_app::backend::wsl::{parse_doctor, parse_start_line, parse_status, WslBackend, WslCommand};
use beringia_app::backend::{Backend, Event, PhaseState};
use beringia_app::model::machine::Phase;

fn fixture(name: &str) -> String {
    std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name),
    )
    .unwrap()
}

#[test]
fn start_lines_become_phase_events() {
    let evs: Vec<Event> = fixture("start_ok.jsonl").lines().filter_map(parse_start_line).collect();
    assert_eq!(evs.len(), 5);
    match &evs[4] {
        Event::Phase {
            phase: Phase::Desktop,
            state: PhaseState::Done,
            run_id: Some(r),
            ..
        } => assert_eq!(r, "20261214-040000"),
        other => panic!("{other:?}"),
    }
    let failed: Vec<Event> = fixture("start_failed.jsonl")
        .lines()
        .filter_map(parse_start_line)
        .collect();
    assert!(
        matches!(&failed[1], Event::Phase { phase: Phase::Kernel, state: PhaseState::Failed, error: Some(e), .. } if e == "XNU halted")
    );
    assert_eq!(parse_start_line("not json"), None);
    assert_eq!(
        parse_start_line(r#"{"phase": "nonsense", "state": "done", "t": 1}"#),
        None
    );
}

#[test]
fn stats_lines_become_figures() {
    use beringia_app::backend::wsl::parse_stats_line;
    match parse_stats_line(
        r#"{"cpu_user": 14.0, "cpu_system": 9.0, "cores": [], "mem_used": 5120000000, "pressure": "normal"}"#,
    ) {
        Some(Event::Figures(f)) => {
            assert_eq!(
                (f.cpu_user, f.mem_used, f.pressure.as_deref()),
                (Some(14.0), Some(5_120_000_000), Some("normal"))
            );
            assert_eq!(f.mem_wired, None);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(parse_stats_line("{"), None);
}

#[test]
fn the_run_queue_as_runq_list_prints_it() {
    use beringia_app::backend::wsl::parse_queue;
    let q = parse_queue(&fixture("runq-list.json")).unwrap();
    assert!(!q.paused);
    assert_eq!(q.running.as_ref().map(|j| j.name.as_str()), Some("k5-boot-speed-3v3"));
    assert_eq!(q.waiting.len(), 1);
    assert_eq!(q.events[0], ("k5-accept-25F80 rc=0 (18m11s)".into(), "05:06".into()));
    assert!(parse_queue("{").is_none());
}

#[test]
fn status_and_doctor() {
    assert_eq!(
        parse_status(&fixture("status_running.json")),
        Some(Event::Status {
            state: "running".into(),
            run_id: "20261214-040000".into()
        })
    );
    let checks = parse_doctor(&fixture("doctor.json")).unwrap();
    assert_eq!(checks.len(), 3);
    assert_eq!((checks[1].id.as_str(), checks[1].ok()), ("memory_reservation", false));
    assert!(parse_doctor("[{").is_err());
}

#[cfg(unix)]
#[test]
fn the_backend_runs_the_command_and_the_model_follows() {
    use beringia_app::model::machine::Power;
    use beringia_app::model::{Action, Model};
    let cli = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-beringia.sh");
    let mut b = WslBackend::new(WslCommand {
        distro: None,
        cli: cli.to_string_lossy().into_owned(),
    });
    let mut m = Model::default();
    let until = |m: &mut Model, b: &mut WslBackend, f: &dyn Fn(&Model) -> bool| {
        let end = Instant::now() + Duration::from_secs(10);
        while Instant::now() < end {
            m.apply_all(b.poll());
            if f(m) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    };
    assert!(
        until(&mut m, &mut b, &|m| m.wsl_up && !m.doctor.is_empty()),
        "status and doctor at the start"
    );
    // the fake status says running; a real stopped machine is what Start needs
    m.machine.power = Power::Off { last: None };
    m.act(Action::Start, &mut b).unwrap();
    assert!(until(
        &mut m,
        &mut b,
        &|m| matches!(&m.machine.power, Power::Running { run_id, .. } if run_id == "20261214-040000")
    ));
}

#[test]
fn a_missing_command_means_wsl_is_down() {
    let mut b = WslBackend::new(WslCommand {
        distro: None,
        cli: "/nonexistent/beringia".into(),
    });
    let end = Instant::now() + Duration::from_secs(10);
    let mut seen = None;
    while Instant::now() < end && seen.is_none() {
        seen = b.poll().into_iter().find_map(|e| match e {
            Event::Wsl { up } => Some(up),
            _ => None,
        });
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(seen, Some(false));
}

/// The window sleeps until something asks for a frame: the backend must wake it when its threads have news (it
/// showed "WSL 不可用" until the next mouse move, 2026-12-14).
#[cfg(unix)]
#[test]
fn the_backend_wakes_the_window_with_news() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    let cli = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-beringia.sh");
    let b = WslBackend::new(WslCommand {
        distro: None,
        cli: cli.to_string_lossy().into_owned(),
    });
    let woken = Arc::new(AtomicUsize::new(0));
    let w = woken.clone();
    b.set_waker(move || {
        w.fetch_add(1, Ordering::SeqCst);
    });
    let end = Instant::now() + Duration::from_secs(10);
    while woken.load(Ordering::SeqCst) == 0 && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(woken.load(Ordering::SeqCst) > 0, "no wake-up for the status");
}
