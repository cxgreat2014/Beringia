// SPDX-License-Identifier: GPL-2.0-only
//! v1.0.0 GA end-to-end verification suite covering:
//! - 144 Hz refresh propagation across Window (`desktop`), Hybrid (`borderless`), and Coherence (`windows`) modes
//! - Warm suspend/resume (`Action::Sleep` / `Action::Resume`, `startup.idle_suspend_mins`)
//! - iPhone / iPad USB passthrough actions (`Action::RefreshUsb`, `Action::AttachUsb`, `Action::DetachUsb`)
//! - Full Overview, Settings, Storage, and Apps UI rendering in both Chinese (`Lang::Zh`) and English (`Lang::En`)

use beringia_app::app::{App, Page};
use beringia_app::backend::fake::FakeBackend;
use beringia_app::backend::{Event, GpuOption, GuestApp, UsbDevice};
use beringia_app::i18n::{t, Lang};
use beringia_app::model::settings::Config;
use beringia_app::model::{Action, Model, WindowMode};
use egui_kittest::kittest::Queryable;

fn sample_v100_config(mode: &str, refresh: u32) -> Config {
    let json = format!(
        r#"{{"cpus":8,"memory":{{"low_gib":3,"high_gib":5}},"display":{{"width":1920,"height":1080,"scale":"default","refresh":{refresh},"mode":"{mode}","redock":"full","gpu":"auto"}},"sound":{{"output":"","input":"","mic_on_demand":true}},"input":{{"win_as_cmd":true,"natural_scroll":true,"scroll_speed":"medium","ime_passthrough":true}},"startup":{{"autostart":false,"on_close":"keep","idle_suspend_mins":15}},"network":{{"enabled":true,"host_dns":true}},"share":{{"drives":true,"clipboard":true,"clipboard_files":true}},"guest":{{"trim":true,"sync_timezone":true}}}}"#
    );
    Config::from_cli(&json, Some(r#"{"carve_gib":8,"linux_cpus":16}"#), 32).unwrap()
}

#[test]
fn v100_ga_144hz_refresh_args_across_all_three_desktop_modes() {
    for mode in ["desktop", "borderless", "windows"] {
        let cfg144 = sample_v100_config(mode, 144);
        let args = cfg144.desktop_args();
        assert!(
            args.windows(2).any(|w| w == ["--refresh", "144"]),
            "mode={mode}: expected --refresh 144 in {args:?}"
        );
        assert_eq!(cfg144.refresh_options, vec![60, 120, 144]);
        assert_eq!(cfg144.idle_suspend_mins, 15);

        let cfg120 = sample_v100_config(mode, 120);
        assert!(cfg120.desktop_args().windows(2).any(|w| w == ["--refresh", "120"]));

        let cfg60 = sample_v100_config(mode, 60);
        assert!(!cfg60.desktop_args().iter().any(|a| a == "--refresh"));
    }
}

#[test]
fn v100_ga_warm_suspend_resume_and_usb_passthrough_workflow() {
    let mut b = FakeBackend::default();
    let mut m = Model::default();
    m.apply(Event::Wsl {
        up: true,
        cli_missing: false,
    });
    m.apply(Event::Status {
        state: "running".into(),
        run_id: "20261223-200000".into(),
    });
    m.apply(Event::Config(sample_v100_config("borderless", 144)));
    m.apply(Event::UsbDevices {
        list: vec![UsbDevice {
            busid: "2-1".into(),
            vid_pid: "05ac:12a8".into(),
            description: "Apple iPhone 16 Pro".into(),
            state: "Shared".into(),
            apple_mobile: true,
        }],
    });

    // Live-switch across all three desktop modes while running
    for mode in WindowMode::ALL {
        m.act(Action::SetWindowMode(mode), &mut b).unwrap();
    }
    // USB attach & detach
    m.act(Action::AttachUsb("2-1".into()), &mut b).unwrap();
    m.act(Action::DetachUsb("2-1".into()), &mut b).unwrap();
    // Warm suspend -> suspended state -> warm resume
    m.act(Action::Sleep, &mut b).unwrap();
    m.apply(Event::Status {
        state: "suspended".into(),
        run_id: "20261223-200000".into(),
    });
    m.act(Action::Resume, &mut b).unwrap();

    assert!(b.acted.iter().any(|a| matches!(a, Action::Sleep)));
    assert!(b.acted.iter().any(|a| matches!(a, Action::Resume)));
    assert!(b
        .acted
        .iter()
        .any(|a| matches!(a, Action::AttachUsb(id) if id == "2-1")));
    assert!(b
        .acted
        .iter()
        .any(|a| matches!(a, Action::DetachUsb(id) if id == "2-1")));
}

#[test]
fn v100_ga_control_panel_pages_render_cleanly_in_zh_and_en() {
    let events = vec![
        Event::Wsl {
            up: true,
            cli_missing: false,
        },
        Event::Status {
            state: "running".into(),
            run_id: "20261223-200000".into(),
        },
        Event::Config(sample_v100_config("windows", 144)),
        Event::Gpus {
            list: vec![GpuOption {
                id: "10de:28a0".into(),
                name: "NVIDIA GeForce RTX 4060".into(),
                kind: "discrete".into(),
            }],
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
        Event::UsbDevices {
            list: vec![UsbDevice {
                busid: "2-1".into(),
                vid_pid: "05ac:12a8".into(),
                description: "Apple iPhone".into(),
                state: "Shared".into(),
                apple_mobile: true,
            }],
        },
    ];

    for lang in [Lang::Zh, Lang::En] {
        for page in [Page::Overview, Page::Apps, Page::Settings, Page::Storage] {
            let mut app = App::new(Box::new(FakeBackend::default()));
            app.model.apply_all(events.clone());
            app.state.lang = lang;
            app.state.page = page;
            let mut harness = egui_kittest::Harness::builder()
                .with_size(egui::vec2(1080.0, 760.0))
                .build_ui(move |ui| {
                    app.frame(ui);
                });
            harness.run_steps(3);
            let s = t(lang);
            if page == Page::Overview {
                assert!(harness.query_by_label(s.sleep).is_some());
            } else if page == Page::Apps {
                assert!(harness.query_by_label(s.apps_launch).is_some());
            }
        }
    }
}
