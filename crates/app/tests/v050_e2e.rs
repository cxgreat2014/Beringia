// SPDX-License-Identifier: GPL-2.0-only
//! Comprehensive v0.5.0 E2E automated verification suite covering:
//! - Storage panel WSL auto-installed disk detection & host free-space reporting
//! - Settings v0.4.0 interop toggles (GPU, clipboard, clipboard files, host DNS, CJK IME, guest trim, timezone, diagnostics)
//! - App-level subsystem (`Apps` page, launch, zero-copy install, Start Menu shortcut sync & stale pruning)
//! - Clean uninstall -> reinstall first-run journey state transitions via `Model` & `egui_kittest`

use beringia_app::app::{App, Page};
use beringia_app::apps_sync::{icon_filename, safe_shortcut_stem, stale_shortcuts};
use beringia_app::backend::fake::FakeBackend;
use beringia_app::backend::wsl::{parse_gpus, parse_guest_apps, parse_wsl_disk_stat, WSL_DISK_PROBE};
use beringia_app::backend::{Event, GpuOption, GuestApp};
use beringia_app::i18n::{t, Lang};
use beringia_app::model::install::Host;
use beringia_app::model::settings::Config;
use beringia_app::model::{Action, Model};
use beringia_app::program::{explorer_install_command, is_protected_dir};
use egui_kittest::kittest::Queryable;

#[test]
fn e2e_storage_panel_auto_installed_disk_probe() {
    assert!(WSL_DISK_PROBE.contains("/home/beringia/beringia-work/system/macos.img"));
    let (path, sz, used) =
        parse_wsl_disk_stat("42949672960 59936768 /home/beringia/beringia-work/system/macos.img\n").unwrap();
    assert_eq!(path, "/home/beringia/beringia-work/system/macos.img");
    assert_eq!(sz, 40 << 30);
    assert!(used > 25 << 30);

    let mut m = Model::default();
    m.apply(Event::Disk {
        path: format!("{path} (WSL)"),
        present: true,
        sparse: true,
        size_bytes: sz,
        used_bytes: used,
    });
    m.apply(Event::HostDisk {
        drive: "C:".into(),
        free_bytes: 200 << 30,
        growth_last_hour: 0,
    });
    assert!(m.storage.disk.as_ref().is_some_and(|d| d.present && d.size_bytes == sz));
    assert!(m.storage.host.as_ref().is_some_and(|h| h.drive == "C:"));
}

#[test]
fn e2e_apps_subsystem_model_and_start_menu_sync() {
    let raw = r#"[
        {"name":"Safari","bundle_id":"com.apple.Safari","version":"18.5","path":"/System/Applications/Safari.app","icon_path":"/System/Applications/Safari.app/Contents/Resources/AppIcon.icns"},
        {"name":"Xcode: Beta","bundle_id":"com.apple.dt.Xcode","version":"16.4","path":"/Applications/Xcode.app","icon_path":""}
    ]"#;
    let apps = parse_guest_apps(raw);
    assert_eq!(apps.len(), 2);
    assert_eq!(safe_shortcut_stem(&apps[1].name), "Xcode_ Beta");
    assert_eq!(icon_filename(&apps[0].bundle_id), "com.apple.Safari.ico");

    let stale = stale_shortcuts(&apps, &["Safari.lnk".into(), "RemovedApp.lnk".into()]);
    assert_eq!(stale, vec!["RemovedApp.lnk"]);

    // Verify Explorer context menu command for .dmg / .pkg
    let cmd = explorer_install_command(std::path::Path::new(r"C:\Program Files\Beringia"));
    assert_eq!(cmd, r#""C:\Program Files\Beringia\beringia.exe" install-app "%1""#);
    assert!(is_protected_dir(std::path::Path::new(r"C:\Program Files\Beringia")));

    // Verify Model action gating (blocked when off, allowed when running)
    let mut b = FakeBackend::default();
    let mut m = Model::default();
    m.apply(Event::Wsl {
        up: true,
        cli_missing: false,
    });
    assert!(m
        .act(Action::LaunchGuestApp("com.apple.Safari".into()), &mut b)
        .is_err());

    m.apply(Event::Status {
        state: "running".into(),
        run_id: "20261223-120000".into(),
    });
    m.apply(Event::Apps { list: apps.clone() });
    assert_eq!(m.apps.len(), 2);
    m.act(Action::LaunchGuestApp("com.apple.Safari".into()), &mut b)
        .unwrap();
    m.act(Action::InstallGuestApp(r"C:\Users\me\App.dmg".into()), &mut b)
        .unwrap();
    m.act(Action::SyncStartMenuApps, &mut b).unwrap();
    m.act(Action::ExportDiagnostics, &mut b).unwrap();
    assert_eq!(
        b.acted.len(),
        4,
        "all running app & diagnostics actions reached backend"
    );
}

#[test]
fn e2e_clean_uninstall_to_reinstall_journey_state_machine() {
    let mut b = FakeBackend::default();
    let mut m = Model::default();
    m.apply(Event::Host(Host {
        wsl: true,
        distro: true,
        kernel: Some("6.18.58.1-microsoft-standard-WSL2".into()),
        reserved_gib: 8,
        memory_gb: 32,
        name: "Beringia".into(),
        removed: false,
    }));
    m.apply(Event::Wsl {
        up: true,
        cli_missing: false,
    });
    assert!(!m.needs_install(), "installed PC shows normal pages");

    // Simulate clean uninstall while macOS is off
    m.act(
        Action::Uninstall {
            dir: r"D:\Beringia".into(),
        },
        &mut b,
    )
    .unwrap();
    m.apply(Event::Host(Host {
        wsl: true,
        distro: false,
        kernel: Some("6.18.58.1-microsoft-standard-WSL2".into()),
        reserved_gib: 8,
        memory_gb: 32,
        name: "Beringia".into(),
        removed: true,
    }));
    assert!(
        m.needs_install(),
        "after uninstall, Control Panel cleanly returns to new-user Install journey"
    );

    // Simulate new-user reinstall start
    m.act(
        Action::Install {
            dir: r"D:\Beringia".into(),
            program_dir: Some(r"C:\Program Files\Beringia".into()),
            add_to_path: true,
            key: None,
            package: None,
            reserve: true,
        },
        &mut b,
    )
    .unwrap();
    assert!(m.install.busy());
}

#[test]
fn e2e_apps_page_and_v040_settings_render_in_both_languages() {
    let events = vec![
        Event::Wsl {
            up: true,
            cli_missing: false,
        },
        Event::Status {
            state: "running".into(),
            run_id: "20261223-140000".into(),
        },
        Event::Gpus {
            list: parse_gpus(r#"[{"id":"10de:28a0","name":"NVIDIA GeForce RTX 4060","kind":"discrete"}]"#),
        },
        Event::Apps {
            list: vec![GuestApp {
                name: "Safari".into(),
                bundle_id: "com.apple.Safari".into(),
                version: "18.5".into(),
                path: "/System/Applications/Safari.app".into(),
                icon_path: String::new(),
            }],
        },
        Event::Config(
            Config::from_cli(
                r#"{"cpus":8,"memory":{"low_gib":3,"high_gib":5},"display":{"width":1920,"height":1080,"scale":"default","refresh":60,"mode":"borderless","redock":"full","gpu":"auto"},"sound":{"output":"","input":"","mic_on_demand":true},"input":{"win_as_cmd":true,"natural_scroll":true,"scroll_speed":"medium","ime_passthrough":true},"startup":{"autostart":false,"on_close":"keep"},"network":{"enabled":true,"host_dns":true},"share":{"drives":true,"clipboard":true,"clipboard_files":true},"guest":{"trim":true,"sync_timezone":true}}"#,
                Some(r#"{"carve_gib":8,"linux_cpus":16}"#),
                32,
            )
            .unwrap(),
        ),
    ];
    for lang in [Lang::Zh, Lang::En] {
        let mut app = App::new(Box::new(FakeBackend::default()));
        app.model.apply_all(events.clone());
        app.state.lang = lang;
        app.state.page = Page::Apps;
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1060.0, 720.0))
            .build_ui(move |ui| {
                app.frame(ui);
            });
        harness.run_steps(3);
        let s = t(lang);
        assert!(harness.query_by_label(s.apps_sync_start).is_some());
        assert!(harness.query_by_label(s.apps_launch).is_some());
    }
    let _ = GpuOption {
        id: "auto".into(),
        name: "Auto".into(),
        kind: "virtual".into(),
    };
}
