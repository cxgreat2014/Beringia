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
    // macOS's own setup is on the screen (an install whose user sets macOS up, at its first start)
    assert_eq!(
        parse_start_line(
            r#"{"phase": "setup", "state": "waiting", "t": 41.5, "hint": "finish macOS's setup in the window"}"#
        ),
        Some(Event::Setup {
            t: 41.5,
            hint: "finish macOS's setup in the window".into()
        })
    );
    assert_eq!(parse_start_line(r#"{"phase": "setup", "state": "done", "t": 1}"#), None);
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

/// The run queue's reader: r0's runq-list.py through `python3 -I`, anything else run as it is.
#[cfg(unix)]
#[test]
fn the_queue_reader_runs_python_only_for_a_python_file() {
    use beringia_app::backend::wsl::queue_reader;
    let c = WslCommand {
        distro: None,
        cli: "beringia".into(),
    };
    let py = queue_reader(&c, "/r0/runq-list.py");
    assert_eq!(py.get_program(), "python3");
    assert_eq!(py.get_args().collect::<Vec<_>>(), ["-I", "/r0/runq-list.py"]);
    let sh = queue_reader(&c, "/x/fake-runq-list.sh");
    assert_eq!(sh.get_program(), "/x/fake-runq-list.sh");
    assert_eq!(sh.get_args().count(), 0);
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
    // developer mode: dev.queue names the run queue's reader (fixtures/fake-runq-list.sh), whose JSON the model takes
    assert!(
        until(&mut m, &mut b, &|m| m
            .queue
            .as_ref()
            .is_some_and(|q| q.waiting.len() == 1 && !q.paused)),
        "the run queue"
    );
    // a running macOS's own version, once per run (the panel showed "macOS —" on the real machine, run 20261214-145947)
    assert!(
        until(&mut m, &mut b, &|m| m.machine.version
            == Some(("26.5.1".to_string(), "25F80".to_string()))),
        "sw_vers of the running macOS"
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
            Event::Wsl { up, cli_missing } => Some((up, cli_missing)),
            _ => None,
        });
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(seen, Some((false, false)));
}

/// WSL answers but has no beringia (`wsl.exe -- beringia` exits 127, "command not found"): said apart from WSL being
/// down, a development distribution without `cargo xtask install`'s link showed "WSL 不可用" (2026-12-15).
#[cfg(unix)]
#[test]
fn a_distribution_without_beringia_is_not_wsl_down() {
    let cli = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/no-beringia.sh");
    let mut b = WslBackend::new(WslCommand {
        distro: None,
        cli: cli.to_string_lossy().into(),
    });
    let end = Instant::now() + Duration::from_secs(10);
    let mut seen = None;
    while Instant::now() < end && seen.is_none() {
        seen = b.poll().into_iter().find_map(|e| match e {
            Event::Wsl { up, cli_missing } => Some((up, cli_missing)),
            _ => None,
        });
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(seen, Some((false, true)));
    let mut m = beringia_app::model::Model::default();
    m.apply_all(vec![Event::Wsl {
        up: false,
        cli_missing: true,
    }]);
    let s = beringia_app::i18n::t(beringia_app::i18n::Lang::Zh);
    assert_eq!(beringia_app::app::power_text(s, &m).0, s.cli_missing);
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

/// The configuration page reads beringia's configuration (G4): `config show --json` and `config limits`.
#[test]
fn the_configuration_from_the_cli() {
    use beringia_app::model::settings::Config;
    let show =
        std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/config-show.json"))
            .unwrap();
    let c = Config::from_cli(&show, Some(r#"{"carve_gib": 8, "linux_cpus": 20}"#), 32).unwrap();
    // macOS's memory is what WSL reserves (a run takes all of the carve; memory.low_gib/high_gib are no boot's), the
    // configuration's only where the reservation is unknown (run 20261214-145947: 7 shown, 8 GiB reserved)
    assert_eq!(
        (c.cpus, c.host_cpus, c.memory_gb, c.host_memory_gb, c.carve_gb),
        (8, 20, 8, 32, 8)
    );
    assert_eq!(Config::from_cli(&show, None, 32).unwrap().memory_gb, 7);
    assert_eq!(
        (c.width, c.height, c.refresh, c.scale.as_str()),
        (1920, 1080, 60, "default")
    );
    assert!(c.win_as_cmd && c.natural_scroll && c.mic_on_demand && !c.autostart && !c.on_close_sleep);
    assert_eq!(c.audio_out, None);
    assert!(Config::from_cli("beringia: not json", None, 32).is_none());
    // what the page changes, as `beringia config set` pairs
    let mut n = c.clone();
    n.memory_gb = 9;
    n.refresh = 144;
    n.mode = "borderless".into();
    n.on_close_sleep = true;
    let keys = c.changes(&n);
    let want: Vec<(String, String)> = [
        ("memory.low_gib", "3"),
        ("memory.high_gib", "6"),
        ("display.refresh", "144"),
        ("display.mode", "borderless"),
        ("startup.on_close", "sleep"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    assert_eq!(keys, want);
    assert_eq!(c.mode, "desktop", "display.mode unset: the desktop mode");
    assert_eq!(
        n.restart_changes(&c),
        2,
        "memory and refresh wait for the next start; display.mode hot-switches live"
    );
    // the desktop window's flags
    assert_eq!(
        c.desktop_args(),
        [
            "--win-key",
            "command",
            "--scroll",
            "natural",
            "--scroll-speed",
            "medium",
            "--redock",
            "full",
            "--ime-mode",
            "macos"
        ]
    );
    let mut d = c.clone();
    d.win_as_cmd = false;
    d.natural_scroll = false;
    d.scroll_speed = "fast".into();
    d.redock = "explicit".into();
    d.ime_mode = "windows".into();
    d.audio_out = Some("扬声器 (Realtek Audio)".into());
    assert_eq!(
        d.desktop_args(),
        [
            "--win-key",
            "windows",
            "--scroll",
            "reverse",
            "--scroll-speed",
            "fast",
            "--redock",
            "explicit",
            "--sound-output",
            "扬声器 (Realtek Audio)",
            "--ime-mode",
            "windows"
        ]
    );
}

/// A change on the page reaches `beringia config set`, and the configuration is read back.
#[cfg(unix)]
#[test]
fn the_backend_writes_the_configuration() {
    use beringia_app::model::Model;
    let log = std::env::temp_dir().join(format!("fake-beringia-set-{}.log", std::process::id()));
    let _ = std::fs::remove_file(&log);
    let cli = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-beringia.sh");
    let mut b = WslBackend::new(WslCommand {
        distro: None,
        cli: cli.to_string_lossy().into_owned(),
    });
    let mut m = Model::default();
    let end = Instant::now() + Duration::from_secs(10);
    while m.config.is_none() && Instant::now() < end {
        m.apply_all(b.poll());
        std::thread::sleep(Duration::from_millis(20));
    }
    let c = m.config.clone().expect("the configuration is read at the start");
    let mut n = c.clone();
    n.cpus = 6;
    n.natural_scroll = false;
    m.configure(n.clone(), &mut b).unwrap();
    assert_eq!(m.config.as_ref(), Some(&n), "the model shows the change at once");
    let end = Instant::now() + Duration::from_secs(10);
    let mut text = String::new();
    while Instant::now() < end {
        text = std::fs::read_to_string(&log).unwrap_or_default();
        if text.lines().count() >= 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(text, "cpus=6\ninput.natural_scroll=false\n");
    let _ = std::fs::remove_file(&log);
}

/// G5c.4: the install's lines become its events; the package's Windows path is given as WSL sees it.
#[test]
fn macos_install_lines_and_the_packages_path() {
    use beringia_app::backend::wsl::{parse_install_line, wsl_path};
    use beringia_app::backend::Event;
    let e = parse_install_line(r#"{"step": "cryptexes", "state": "running", "progress": 0.5, "message": "boot"}"#);
    match e {
        Some(Event::MacosInstall(i)) => assert_eq!((i.step.as_str(), i.progress), ("cryptexes", 0.5)),
        other => panic!("{other:?}"),
    }
    assert!(parse_install_line("not json").is_none());
    assert_eq!(
        wsl_path(r"C:\Users\a\AppData\Local\Beringia\downloads\macOS-26.5.1-25F80.zip").as_deref(),
        Some("/mnt/c/Users/a/AppData/Local/Beringia/downloads/macOS-26.5.1-25F80.zip")
    );
    assert_eq!(wsl_path(r"D:\x").as_deref(), Some("/mnt/d/x"));
    assert_eq!(wsl_path(r"\\server\share\x"), None);
}

/// G5c.1: the panel uses the runtime's distribution when `wsl -l -q` lists it (UTF-16, as wsl.exe writes).
#[test]
fn the_runtime_distribution_is_found_in_wsls_list() {
    use beringia_app::backend::wsl::lists_runtime_distro;
    let utf16 = |s: &str| s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect::<Vec<u8>>();
    assert!(lists_runtime_distro(&utf16("Ubuntu-24.04\r\nBeringia\r\n")));
    assert!(!lists_runtime_distro(&utf16("Ubuntu-24.04\r\nBeringiaTest\r\n")));
    assert!(!lists_runtime_distro(b""));
}

/// G5c.4: an install that ends without its last step done or a failure (sudo asked for a password, the program died)
/// is a failure the card shows, with what it wrote; otherwise the card would stay busy and 安装 never come back.
#[test]
fn an_install_that_ends_unfinished_is_a_failure() {
    use beringia_app::backend::wsl::install_end;
    use beringia_app::model::updates::MacosInstall;
    let m = |step: &str, state: &str| MacosInstall {
        step: step.into(),
        state: state.into(),
        progress: 0.5,
        message: String::new(),
    };
    assert_eq!(install_end(Some(&m("system", "done")), true, ""), None);
    assert_eq!(install_end(Some(&m("cryptexes", "failed")), false, "x"), None);
    let e = install_end(None, false, "sudo: a password is required\n").unwrap();
    assert!(e.failed() && e.message.contains("password"), "{e:?}");
    assert_eq!(e.step, "unpack");
    let e = install_end(Some(&m("cryptexes", "running")), true, "").unwrap();
    assert!(e.failed() && e.step == "cryptexes", "{e:?}");
}

/// The first start of a new install shows macOS's own setup (docs/adr/0018-the-user-sets-macos-up.md): the step that
/// asks for that start says so, in both languages.
#[test]
fn the_first_start_step_says_macos_asks_to_be_set_up() {
    use beringia_app::i18n::{t, Lang};
    assert!(t(Lang::En).step3_hint.contains("set it up in its window"));
    assert!(t(Lang::Zh).step3_hint.contains("在窗口里完成 macOS 的设置"));
}

// --- the first-run install's last stage: `beringia setup --json` (plan 2026-12-18-first-run-install, Task 4) ---

#[test]
fn a_setup_line_is_a_tenth_of_the_setup_stage() {
    use beringia_app::backend::wsl::parse_setup_line;
    let l = parse_setup_line(r#"{"step": "xnu.build", "state": "running", "progress": 0.5, "message": "compiling"}"#)
        .unwrap();
    assert_eq!((l.stage.as_str(), l.state.as_str()), ("setup", "running"));
    assert!((l.progress - 0.45).abs() < 0.001, "{}", l.progress);
    assert_eq!(l.message, "xnu.build: compiling");
    // a step that ended is its whole tenth, and the stage goes on
    let l = parse_setup_line(
        r#"{"step": "runtime.link", "state": "skipped", "progress": 1.0, "message": "inputs and output unchanged"}"#,
    )
    .unwrap();
    assert_eq!(l.state, "running");
    assert!((l.progress - 0.1).abs() < 0.001);
}

#[test]
fn the_last_step_done_is_the_stage_done() {
    use beringia_app::backend::wsl::parse_setup_line;
    for step in ["image.prepare", "image.warm"] {
        for state in ["done", "skipped"] {
            let l = parse_setup_line(&format!(
                r#"{{"step": "{step}", "state": "{state}", "progress": 1.0, "message": "{step} complete"}}"#
            ))
            .unwrap();
            assert_eq!((l.state.as_str(), l.progress), ("done", 1.0), "{step} {state}");
        }
    }
}

#[test]
fn a_failed_step_is_the_stage_failed_with_its_reason() {
    use beringia_app::backend::wsl::parse_setup_line;
    let l = parse_setup_line(
        r#"{"step": "kdk.import", "state": "failed", "progress": 0.0, "message": "KDK build mismatch: found 25A353, expected 25F80"}"#,
    )
    .unwrap();
    assert_eq!(l.state, "failed");
    assert_eq!(
        l.message,
        "kdk.import: KDK build mismatch: found 25A353, expected 25F80"
    );
}

#[test]
fn a_line_that_is_not_json_is_none() {
    use beringia_app::backend::wsl::parse_setup_line;
    assert_eq!(parse_setup_line("make: Entering directory"), None);
    assert_eq!(parse_setup_line(""), None);
}

/// The panel does not link the CLI: its copy of setup's step order is checked against setup's source.
#[test]
fn the_setup_steps_are_setup_s() {
    use beringia_app::backend::wsl::SETUP_STEPS;
    let src =
        std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../cli/src/install/setup.rs")).unwrap();
    let from = src.find("const COMMON: [&str; 9] = [").expect("setup.rs's COMMON");
    let body = &src[from..from + src[from..].find("];").unwrap()];
    let theirs: Vec<&str> = body.split('"').skip(1).step_by(2).collect();
    assert_eq!(theirs, SETUP_STEPS);
}

#[test]
fn setup_lines_stream_through_the_fixture() {
    use beringia_app::backend::wsl::setup_lines;
    let cli = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-beringia.sh");
    let c = WslCommand {
        distro: None,
        cli: cli.to_string_lossy().into_owned(),
    };
    let mut lines = Vec::new();
    let r = setup_lines(
        c.command(&["setup", "--json", "--kdk-file", "/k.dmg", "--update-file", "/u.zip"]),
        &mut |l| lines.push(l),
    );
    assert_eq!(r, Ok(()));
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0].message, "runtime.link: starting runtime.link /k.dmg /u.zip");
    assert_eq!(lines[2].state, "done");
    // a setup that ends badly without saying which step: what it wrote last on stderr
    let mut none = Vec::new();
    let r = setup_lines(c.command(&["setup", "--json", "--only", "broken"]), &mut |l| {
        none.push(l)
    });
    assert_eq!(r, Err("sudo: a password is required".to_string()));
    assert!(none.is_empty());
}

/// The key reaches the distribution on standard input, never as an argument.
#[test]
fn the_key_s_script_takes_it_from_standard_input() {
    use beringia_app::backend::wsl::{key_script, KEY_FILE};
    let dir = std::env::temp_dir().join(format!("beringia-key-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let key = "k".repeat(64);
    assert!(!key_script().contains(&key));
    let mut child = std::process::Command::new("sh")
        .args(["-c", key_script()])
        .env("HOME", &dir)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    child.stdin.take().unwrap().write_all(key.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let file = dir.join(KEY_FILE);
    // the script says where the key is: the path the configuration is given
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), file.to_string_lossy());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), key);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn wsl_disk_probe_and_gpus_parser_work() {
    use beringia_app::backend::wsl::{parse_gpus, parse_wsl_disk_stat, WSL_DISK_PROBE};
    assert!(WSL_DISK_PROBE.contains("/home/beringia/beringia-work/system/macos.img"));
    assert_eq!(
        parse_wsl_disk_stat("42949672960 59936768 /home/beringia/beringia-work/system/macos.img\n"),
        Some((
            "/home/beringia/beringia-work/system/macos.img".into(),
            42_949_672_960,
            59_936_768 * 512
        ))
    );
    assert_eq!(parse_wsl_disk_stat("bad"), None);

    let gpus = parse_gpus(r#"[{"id":"10de:28a0","name":"RTX 4060","kind":"discrete"}]"#);
    assert_eq!(gpus.len(), 1);
    assert_eq!(gpus[0].id, "10de:28a0");
    assert!(parse_gpus("not-json").is_empty());
}

#[test]
fn parses_macos_df_into_disk_usage() {
    use beringia_app::backend::wsl::parse_macos_df;
    use beringia_app::backend::Event;
    let sample = "Filesystem 1024-blocks Used Available Capacity iused ifree %iused Mounted on\n/dev/disk3s1s1 41943040 11234560 15000000 43% 400000 1000000 29% /\n/dev/disk3s5 41943040 14000000 15000000 49% 200000 1000000 17% /System/Volumes/Data\n";
    assert_eq!(
        parse_macos_df(sample),
        Some(Event::DiskUsage {
            system: 11234560 * 1024,
            apps: 0,
            docs: 0,
            other: 14000000 * 1024,
            free: 15000000 * 1024,
        })
    );
}

/// End-to-end GUI backend power-cycle test: Start -> Running (run #1) -> Restart (stop + start -> run #2) -> Shutdown -> Off.
#[cfg(unix)]
#[test]
fn wsl_power_lifecycle_start_restart_and_shutdown_e2e() {
    use beringia_app::model::machine::Power;
    use beringia_app::model::{Action, Model};

    let state_dir = std::env::temp_dir().join(format!(
        "beringia-power-e2e-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&state_dir).unwrap();
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-power-beringia.sh");
    let wrapper = state_dir.join("run-fake.sh");
    std::fs::write(
        &wrapper,
        format!(
            "#!/usr/bin/env bash\nexport BERINGIA_FAKE_POWER_DIR=\"{}\"\nexec \"{}\" \"$@\"\n",
            state_dir.display(),
            fixture.display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mut perms = std::fs::metadata(&wrapper).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&wrapper, perms).unwrap();

    let mut b = WslBackend::new(WslCommand {
        distro: None,
        cli: wrapper.to_string_lossy().into_owned(),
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

    // 1. Initial steady state: WSL up, macOS off.
    assert!(
        until(&mut m, &mut b, &|m| m.wsl_up
            && matches!(m.machine.power, Power::Off { .. })),
        "initial stopped state"
    );

    // 2. Cold start -> Running (run #1).
    m.act(Action::Start, &mut b).unwrap();
    assert!(
        until(
            &mut m,
            &mut b,
            &|m| matches!(&m.machine.power, Power::Running { run_id, .. } if run_id == "20261224-010001")
        ),
        "cold start must reach run #1, got {:?}",
        m.machine.power
    );

    // 3. Restart -> stops run #1 and boots fresh run #2.
    m.act(Action::Restart, &mut b).unwrap();
    assert!(
        until(
            &mut m,
            &mut b,
            &|m| matches!(&m.machine.power, Power::Running { run_id, .. } if run_id == "20261224-010002")
        ),
        "restart must reach fresh run #2, got {:?}",
        m.machine.power
    );

    // 4. Orderly shutdown -> Power::Off.
    m.act(Action::Shutdown, &mut b).unwrap();
    assert!(
        until(&mut m, &mut b, &|m| matches!(m.machine.power, Power::Off { .. })),
        "shutdown must reach Power::Off, got {:?}",
        m.machine.power
    );

    // 5. Verify exact CLI power sequence: start -> stop -> start -> stop.
    let calls: Vec<String> = std::fs::read_to_string(state_dir.join("calls.log"))
        .unwrap_or_default()
        .lines()
        .map(String::from)
        .collect();
    assert_eq!(calls, vec!["start", "stop", "start", "stop"]);

    let _ = std::fs::remove_dir_all(&state_dir);
}

#[test]
fn starting_never_wedges_when_instance_stops_externally() {
    use beringia_app::model::machine::{Phase, Power};
    use beringia_app::model::Model;

    let mut m = Model::default();
    m.machine.power = Power::Starting {
        phase: Phase::WindowServer,
        t: 3.0,
    };
    m.apply_all(vec![Event::Status {
        state: "stopped".into(),
        run_id: String::new(),
    }]);
    assert!(
        matches!(m.machine.power, Power::Off { .. }),
        "Power::Starting must clear to Power::Off when status reports stopped, got {:?}",
        m.machine.power
    );
}
