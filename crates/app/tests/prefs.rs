// SPDX-License-Identifier: GPL-2.0-only
//! G4: this program's own settings (language, light or dark, the pill, developer mode) are kept between runs.
use std::path::PathBuf;

use beringia_app::app::{App, AppState};
use beringia_app::backend::fake::FakeBackend;
use beringia_app::i18n::Lang;
use beringia_app::prefs_file::{self, Prefs};
use egui_kittest::Harness;

fn app() -> App {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/scripts/demo_off.json");
    App::new(Box::new(FakeBackend::from_script(&path).unwrap()))
}

fn frames(mut a: App) -> App {
    // a new context each time: its fonts and textures are made again
    a.state.fonts_ready = false;
    a.ground = None;
    a.preview_tex = None;
    let mut h = Harness::builder().with_size(egui::vec2(1240.0, 800.0)).build_ui_state(
        |ui, a: &mut App| {
            a.frame(ui);
        },
        a,
    );
    h.run();
    h.run();
    h.into_state()
}

#[test]
fn kept_between_runs() {
    let dir = std::env::temp_dir().join(format!("beringia-prefs-{}", std::process::id()));
    let file = dir.join("Beringia").join("prefs.json");
    let _ = std::fs::remove_dir_all(&dir);
    // the first run: nothing kept, the defaults; the user turns developer mode on, picks English and dark
    let mut a = app();
    a.keep_prefs(file.clone());
    assert!(!a.state.dev_mode);
    a.state.dev_mode = true;
    a.state.lang = Lang::En;
    a.state.theme_pin = Some(false);
    let _ = frames(a);
    let kept = prefs_file::load(&file).expect("written");
    assert_eq!(
        kept,
        Prefs {
            lang: "en".into(),
            theme: "dark".into(),
            dev_mode: true,
            pill: false,
            updates: Some(beringia_app::model::updates::Switches::default()),
            // beringia answered in this run
            installed: true,
            ..Default::default()
        }
    );
    // the next run starts as the user left it
    let mut b = app();
    b.keep_prefs(file.clone());
    assert!(b.state.dev_mode);
    assert_eq!(b.state.lang, Lang::En);
    assert_eq!(b.state.theme_pin, Some(false));
    // a broken file gives the defaults, and is written over at the next change
    std::fs::write(&file, "{not json").unwrap();
    let mut c = app();
    c.keep_prefs(file.clone());
    assert!(!c.state.dev_mode);
    c.state.pill = true;
    let _ = frames(c);
    assert!(prefs_file::load(&file).unwrap().pill);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Started at Windows sign-in: macOS is started once WSL answers and the configuration still asks for it.
#[test]
fn the_sign_in_launch_starts_macos() {
    use beringia_app::model::Action;
    assert!(beringia_app::autostart::launched_at_sign_in(
        ["--autostart".to_string()]
    ));
    assert!(!beringia_app::autostart::launched_at_sign_in(Vec::<String>::new()));
    assert_eq!(
        beringia_app::autostart::command_line(std::path::Path::new(r"C:\Program Files\Beringia\beringia-ui.exe")),
        r#""C:\Program Files\Beringia\beringia-ui.exe" --autostart"#
    );
    for (autostart, want) in [(true, vec![Action::Start]), (false, vec![])] {
        let mut a = app();
        a.state.start_at_sign_in = true;
        let mut a = frames(a);
        // the demo's configuration says no; the user's says `autostart`
        if let Some(c) = a.model.config.as_mut() {
            c.autostart = autostart;
        }
        a.state.start_at_sign_in = true;
        let a = frames(a);
        assert_eq!(a.backend_actions(), want, "autostart {autostart}");
        assert!(!a.state.start_at_sign_in, "once");
    }
}

/// G5: the update switches are this program's settings, kept between runs; the defaults check and snapshot, and do
/// not download by themselves.
#[test]
fn update_switches_are_kept() {
    let dir = std::env::temp_dir().join(format!("beringia-prefs-upd-{}", std::process::id()));
    let file = dir.join("prefs.json");
    let _ = std::fs::remove_dir_all(&dir);
    let mut a = app();
    a.keep_prefs(file.clone());
    let d = a.state.update_switches;
    assert!(d.auto_check && !d.auto_download && d.snapshot_before);
    a.state.update_switches.auto_check = false;
    a.state.update_switches.auto_download = true;
    let a = frames(a);
    let kept = prefs_file::load(&file).unwrap();
    let mut b = app();
    kept.apply(&mut b.state);
    assert_eq!(b.state.update_switches, a.state.update_switches);
    let _ = std::fs::remove_dir_all(&dir);
}

/// G5: a start with automatic checks asks for one; without, it does not.
#[test]
fn a_start_checks_for_updates_when_automatic() {
    use beringia_app::model::Action;
    let dir = std::env::temp_dir().join(format!("beringia-prefs-chk-{}", std::process::id()));
    let file = dir.join("prefs.json");
    let _ = std::fs::remove_dir_all(&dir);
    let mut a = app();
    a.keep_prefs(file.clone());
    assert_eq!(a.backend_actions(), vec![Action::CheckUpdates]);
    a.state.update_switches.auto_check = false;
    let _ = frames(a);
    let mut b = app();
    b.keep_prefs(file);
    assert_eq!(b.backend_actions(), vec![]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// An install begun and not finished is remembered with its folder; the key never is.
#[test]
fn the_install_s_folder_and_pending_flag_round_trip() {
    let mut st = AppState {
        install_pending: true,
        ..Default::default()
    };
    st.install_form.dir = "D:\\Beringia".into();
    st.install_form.key = "k".repeat(64);
    let p = Prefs::of(&st);
    let text = serde_json::to_string(&p).unwrap();
    assert!(!text.contains("kkkk"));
    let back: Prefs = serde_json::from_str(&text).unwrap();
    let mut st2 = AppState::default();
    back.apply(&mut st2);
    assert!(st2.install_pending);
    assert_eq!(st2.install_form.dir, "D:\\Beringia");
    assert!(!st2.installed);
    st.installed = true;
    let mut st4 = AppState::default();
    Prefs::of(&st).apply(&mut st4);
    assert!(st4.installed, "beringia answered on this PC once");
    assert!(st2.install_form.key.is_empty());
    // a file from before has neither
    let old: Prefs = serde_json::from_str(r#"{"lang":"en","theme":"auto","dev_mode":false,"pill":false}"#).unwrap();
    let mut st3 = AppState::default();
    old.apply(&mut st3);
    assert!(!st3.install_pending);
}
