// SPDX-License-Identifier: GPL-2.0-only
//! The model against the scripted backend: what `beringia start --json` and the other commands report, and the
//! plan's Review Focus cases (wsl_down_then_up, boot_fails_at_kernel, vhdx_missing, host_disk_low).
use std::path::PathBuf;

use beringia_app::backend::fake::FakeBackend;
use beringia_app::backend::Backend;
use beringia_app::model::machine::{LastRun, Phase, Power};
use beringia_app::model::{Action, Blocked, DiskWarning, Model};

fn script(name: &str) -> FakeBackend {
    FakeBackend::from_script(
        &PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/scripts")
            .join(name),
    )
    .unwrap()
}

/// Polls until the script has nothing more to give.
fn drain(model: &mut Model, b: &mut FakeBackend) {
    for _ in 0..32 {
        let evs = b.poll();
        if evs.is_empty() && b.idle() {
            break;
        }
        for e in evs {
            model.apply(e);
        }
    }
}

#[test]
fn model_applies_start_events() {
    let (mut m, mut b) = (Model::default(), script("start_ok.json"));
    drain(&mut m, &mut b);
    assert!(matches!(m.machine.power, Power::Off { last: None }));
    m.act(Action::Start, &mut b).unwrap();
    assert!(matches!(
        m.machine.power,
        Power::Starting {
            phase: Phase::Modules,
            ..
        }
    ));
    m.apply(b.poll().remove(0));
    assert!(
        matches!(
            m.machine.power,
            Power::Starting {
                phase: Phase::Kernel,
                ..
            }
        ),
        "{:?}",
        m.machine.power
    );
    drain(&mut m, &mut b);
    match &m.machine.power {
        Power::Running { run_id, .. } => assert_eq!(run_id, "20261214-040000"),
        other => panic!("{other:?}"),
    }
    assert_eq!(b.acted, vec![Action::Start]);
    // a second start while running is refused by the model, not sent
    assert_eq!(m.act(Action::Start, &mut b), Err(Blocked::AlreadyRunning));
    assert_eq!(b.acted.len(), 1);
}

#[test]
fn failed_boot_returns_to_off_with_reason() {
    let (mut m, mut b) = (Model::default(), script("boot_fails_at_kernel.json"));
    drain(&mut m, &mut b);
    m.act(Action::Start, &mut b).unwrap();
    drain(&mut m, &mut b);
    match &m.machine.power {
        Power::Off {
            last:
                Some(LastRun::Failed {
                    phase,
                    reason,
                    help,
                    log_tail,
                }),
        } => {
            assert_eq!(*phase, Phase::Kernel);
            assert_eq!(reason, "XNU halted");
            assert_eq!(help.as_deref(), Some("see the console log"));
            assert!(log_tail.iter().any(|l| l.contains("panic(cpu 0")), "{log_tail:?}");
        }
        other => panic!("{other:?}"),
    }
    // and Start works again
    assert_eq!(m.act(Action::Start, &mut b), Ok(()));
}

#[test]
fn boot_fails_at_kernel() {
    // the Review Focus name of the same script: the log the overview shows keeps the failure's lines
    let (mut m, mut b) = (Model::default(), script("boot_fails_at_kernel.json"));
    drain(&mut m, &mut b);
    m.act(Action::Start, &mut b).unwrap();
    drain(&mut m, &mut b);
    assert!(m.log.iter().any(|l| l.contains("halted")));
    assert!(!matches!(m.machine.power, Power::Starting { .. }));
}

#[test]
fn wsl_down_then_up() {
    let (mut m, mut b) = (Model::default(), script("wsl_down_then_up.json"));
    m.apply_all(b.poll());
    assert!(m.wsl_up);
    m.apply_all(b.poll());
    assert!(!m.wsl_up);
    assert_eq!(m.act(Action::Start, &mut b), Err(Blocked::WslDown));
    m.apply_all(b.poll());
    assert!(!m.wsl_up, "an empty frame changes nothing");
    m.apply_all(b.poll());
    assert!(m.wsl_up, "recovers by itself");
    assert_eq!(m.act(Action::Start, &mut b), Ok(()));
}

#[test]
fn vhdx_missing() {
    let (mut m, mut b) = (Model::default(), script("vhdx_missing.json"));
    drain(&mut m, &mut b);
    match m.act(Action::Start, &mut b) {
        Err(Blocked::DiskMissing(path)) => assert_eq!(path, "F:\\Beringia\\macOS.vhdx"),
        other => panic!("{other:?}"),
    }
    assert!(b.acted.is_empty(), "nothing is created in its place: {:?}", b.acted);
}

#[test]
fn host_disk_low() {
    let (mut m, mut b) = (Model::default(), script("host_disk_low.json"));
    m.apply_all(b.poll());
    assert_eq!(m.storage.host_warning(), None, "60 GB free, 10 GB an hour");
    m.apply_all(b.poll());
    assert_eq!(
        m.storage.host_warning(),
        Some(DiskWarning::Low {
            drive: "C:".into(),
            free_bytes: 30_000_000_000
        })
    );
    m.apply_all(b.poll());
    assert_eq!(m.storage.host_warning(), Some(DiskWarning::Full { drive: "C:".into() }));
}

#[test]
fn features_not_there_say_so() {
    use beringia_app::model::WindowMode;
    let (mut m, mut b) = (Model::default(), script("start_ok.json"));
    drain(&mut m, &mut b);
    // warm suspend (Sleep) requires a running macOS (v0.6.0)
    assert!(matches!(m.act(Action::Sleep, &mut b), Err(Blocked::NotRunning)));
    m.act(Action::Start, &mut b).unwrap();
    drain(&mut m, &mut b);
    // while running, Sleep warm-suspends and Resume wakes back up
    assert_eq!(m.act(Action::Sleep, &mut b), Ok(()));
    assert!(m.suspended);
    assert_eq!(m.act(Action::Resume, &mut b), Ok(()));
    assert!(!m.suspended);
    // the window mode is the configuration's display.mode (Q-B3), written while macOS runs, for its next start
    assert_eq!(m.act(Action::SetWindowMode(WindowMode::Borderless), &mut b), Ok(()));
    assert_eq!(
        b.acted,
        vec![
            Action::Start,
            Action::Sleep,
            Action::Resume,
            Action::Configure(vec![("display.mode".into(), "borderless".into())])
        ]
    );
}

/// G5: macOS's update is offered when the running build is older than the one Beringia supports (manifest.rs), not
/// when it is that one; its progress is the download's.
#[test]
fn a_macos_update_for_an_older_build_only() {
    use beringia_app::backend::Event;
    use beringia_app::manifest;
    let mut m = Model::default();
    assert_eq!(m.macos_update(), None, "nothing known");
    m.apply(Event::Version {
        product: manifest::MACOS_VERSION.into(),
        build: manifest::MACOS_BUILD.into(),
    });
    assert_eq!(m.macos_update(), None, "the supported build itself");
    m.apply(Event::Version {
        product: "26.0".into(),
        build: "25A353".into(),
    });
    let a = m.macos_update().expect("26.0 is older");
    assert_eq!(
        (a.version.as_str(), a.build.as_str()),
        (manifest::MACOS_VERSION, manifest::MACOS_BUILD)
    );
    assert_eq!((a.downloaded_bytes, a.total_bytes), (0, manifest::macos_update().size));
    m.apply(Event::Download {
        name: manifest::macos_update().name,
        state: "running".into(),
        done: 1000,
        total: manifest::macos_update().size,
        error: String::new(),
    });
    assert_eq!(m.macos_update().unwrap().downloaded_bytes, 1000);
    m.apply(Event::Version {
        product: "27.0".into(),
        build: "26A100".into(),
    });
    assert_eq!(m.macos_update(), None, "newer than Beringia supports: nothing to offer");
}

/// G5c.4: a macOS update installs only while macOS is off, and only once at a time.
#[test]
fn a_macos_update_installs_only_while_macos_is_off() {
    use beringia_app::model::machine::Power;
    let mut m = Model {
        wsl_up: true,
        ..Default::default()
    };
    let mut b = FakeBackend::default();
    m.machine.power = Power::Running {
        run_id: "r".into(),
        responding: true,
    };
    assert_eq!(
        m.act(Action::InstallMacosUpdate { snapshot: false }, &mut b),
        Err(Blocked::AlreadyRunning)
    );
    m.machine.power = Power::Off { last: None };
    assert_eq!(m.act(Action::InstallMacosUpdate { snapshot: false }, &mut b), Ok(()));
    assert!(m.macos_install.as_ref().is_some_and(|i| i.busy()));
    assert_eq!(
        m.act(Action::InstallMacosUpdate { snapshot: false }, &mut b),
        Err(Blocked::AlreadyRunning)
    );
}

/// 测试队列's 查看: the running job's machine, when macOS runs, is its desktop window; otherwise there is no screen
/// (the job builds, or its macOS is not up yet) and the page says so instead of doing nothing.
#[test]
fn the_queues_view_opens_the_desktop_of_a_running_machine() {
    use beringia_app::ui::queue::view_action;
    let mut m = Model {
        wsl_up: true,
        ..Default::default()
    };
    assert_eq!(view_action(&m), None);
    m.machine.power = Power::Running {
        run_id: "20261214-120000".into(),
        responding: true,
    };
    assert_eq!(view_action(&m), Some(Action::OpenDesktop));
}

/// An install whose user sets macOS up: the start waits at macOS's own setup for as long as the person takes, and the
/// overview says so; the login ends the wait.
#[test]
fn a_first_start_waits_at_macoss_setup() {
    use beringia_app::backend::{Event, PhaseState};
    let mut m = Model::default();
    let done = |phase, t| Event::Phase {
        phase,
        state: PhaseState::Done,
        t,
        run_id: None,
        error: None,
        help: None,
    };
    for (ph, t) in [(Phase::Modules, 0.4), (Phase::Kernel, 3.1), (Phase::WindowServer, 14.0)] {
        m.apply(done(ph, t));
    }
    assert!(!m.machine.setup);
    m.apply(Event::Setup {
        t: 41.5,
        hint: "finish macOS's setup in the window".into(),
    });
    assert!(m.machine.setup);
    // still starting, still before the login: the setup is not a failure and not the desktop
    assert!(matches!(
        m.machine.power,
        Power::Starting {
            phase: Phase::Login,
            ..
        }
    ));
    m.apply(done(Phase::Login, 600.0));
    assert!(!m.machine.setup, "the login ends macOS's setup");
    // a start that fails while the setup is shown does not leave the note behind
    m.apply(Event::Setup {
        t: 1.0,
        hint: String::new(),
    });
    m.apply(Event::Phase {
        phase: Phase::Login,
        state: PhaseState::Failed,
        t: 9.0,
        run_id: None,
        error: Some("the run ended".into()),
        help: None,
    });
    assert!(!m.machine.setup);
}

// --- the first-run install (plan 2026-12-18-first-run-install) ---

fn after(json: &str) -> Model {
    let mut b = FakeBackend::from_json(json).unwrap();
    let mut m = Model::default();
    drain(&mut m, &mut b);
    m
}

#[test]
fn needs_install_without_a_distribution() {
    let host = |distro: bool| {
        format!(
            r#"{{"kind":"host","wsl":true,"distro":{distro},"kernel":"6.18.58.1-microsoft-standard-WSL2","reserved_gib":8,"memory_gb":64}}"#
        )
    };
    assert!(
        !Model::default().needs_install(),
        "nothing known yet: no install page flashes up"
    );
    assert!(after(&format!(r#"{{"frames":[[{}]]}}"#, host(false))).needs_install());
    assert!(!after(&format!(
        r#"{{"frames":[[{},{{"kind":"wsl","up":true}}]]}}"#,
        host(true)
    ))
    .needs_install());
    // a development machine: no distribution of that name, and beringia answers from WSL's default one
    assert!(!after(&format!(
        r#"{{"frames":[[{{"kind":"wsl","up":true}},{}]]}}"#,
        host(false)
    ))
    .needs_install());
    assert!(after(&format!(
        r#"{{"frames":[[{},{{"kind":"wsl","up":false,"cli_missing":true}}]]}}"#,
        host(true)
    ))
    .needs_install());
}

fn line(stage: &str, state: &str, progress: f32, message: &str) -> String {
    format!(r#"{{"kind":"install","stage":"{stage}","state":"{state}","progress":{progress},"message":"{message}"}}"#)
}

#[test]
fn overall_counts_done_stages_and_the_running_ones_share() {
    let m = after(&format!(
        r#"{{"frames":[[{},{},{},{},{}]]}}"#,
        line("runtime.fetch", "running", 0.5, ""),
        line("runtime.fetch", "done", 1.0, ""),
        line("runtime.import", "done", 1.0, ""),
        line("memory", "skipped", 1.0, ""),
        line("downloads", "running", 0.5, "7.4 of 19.5 GB"),
    ));
    assert!((m.install.overall() - 0.23).abs() < 0.001, "{}", m.install.overall());
    assert_eq!(
        m.install.lines.len(),
        4,
        "a stage's later line replaces its earlier one"
    );
    assert_eq!(m.install.current().unwrap().stage, "downloads");
    assert!(m.install.busy());
    assert!(!m.install.finished());
}

#[test]
fn a_failed_line_is_the_install_s_failure() {
    let m = after(&format!(
        r#"{{"frames":[[{},{}]]}}"#,
        line("runtime.fetch", "done", 1.0, ""),
        line("runtime.import", "failed", 0.0, "wsl --import failed"),
    ));
    let f = m.install.failed().unwrap();
    assert_eq!(
        (f.stage.as_str(), f.message.as_str()),
        ("runtime.import", "wsl --import failed")
    );
    assert!(!m.install.finished());
    assert!(!m.install.busy());
}

#[test]
fn paused_downloads_are_neither_busy_nor_failed() {
    let m = after(&format!(r#"{{"frames":[[{}]]}}"#, line("downloads", "paused", 0.0, "")));
    assert!(m.install.paused());
    assert!(!m.install.busy());
    assert!(m.install.failed().is_none());
}

#[test]
fn the_last_setup_line_done_finishes_it() {
    let m = after(&format!(
        r#"{{"frames":[[{},{}]]}}"#,
        line("setup", "running", 0.9, "image.prepare: writing"),
        line("setup", "done", 1.0, "image.prepare: image.prepare complete"),
    ));
    assert!(m.install.finished());
    assert!((m.install.overall() - 1.0).abs() < 0.001);
    assert!(!m.install.busy());
}

#[test]
fn an_install_is_sent_with_wsl_down_and_a_new_one_clears_the_old_lines() {
    let mut b = FakeBackend::from_json(&format!(
        r#"{{"frames":[[{}]]}}"#,
        line("runtime.import", "failed", 0.0, "x")
    ))
    .unwrap();
    let mut m = Model::default();
    drain(&mut m, &mut b);
    let a = Action::Install {
        dir: "D:\\Beringia".into(),
        program_dir: Some(r"C:\Program Files\Beringia".into()),
        add_to_path: true,
        key: None,
        package: None,
        reserve: false,
    };
    assert_eq!(m.act(a.clone(), &mut b), Ok(()));
    assert_eq!(b.acted(), vec![a]);
    assert!(m.install.failed().is_none());
    assert!(
        m.install.busy(),
        "from the click until the first line the page shows it running"
    );
}

#[test]
fn a_machine_where_beringia_answered_is_not_asked_to_install_when_wsl_stops() {
    // a development machine (no distribution named Beringia) whose WSL hangs or restarts
    let host = r#"{"kind":"host","wsl":true,"distro":false,"kernel":"6.18.58.1-microsoft-standard-WSL2","reserved_gib":8,"memory_gb":64}"#;
    let m = after(&format!(
        r#"{{"frames":[[{{"kind":"wsl","up":true}},{host}],[{{"kind":"wsl","up":false}}]]}}"#
    ));
    assert!(m.answered);
    assert!(!m.needs_install());
    // known from the run before (prefs.json)
    let mut m = after(&format!(r#"{{"frames":[[{host},{{"kind":"wsl","up":false}}]]}}"#));
    assert!(m.needs_install());
    m.answered = true;
    assert!(!m.needs_install());
    // removed from WSL: nothing is installed again
    let gone = host.replace(r#""wsl":true,"#, r#""wsl":true,"removed":true,"#);
    let m = after(&format!(
        r#"{{"frames":[[{{"kind":"wsl","up":true}},{host}],[{gone}]]}}"#
    ));
    assert!(!m.answered);
    assert!(m.needs_install());
}
