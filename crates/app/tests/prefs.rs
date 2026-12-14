// SPDX-License-Identifier: GPL-2.0-only
//! G4: this program's own settings (language, light or dark, the pill, developer mode) are kept between runs.
use std::path::PathBuf;

use beringia_app::app::App;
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
            pill: false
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
        beringia_app::autostart::command_line(std::path::Path::new(r"C:\Program Files\Beringia\beringia.exe")),
        r#""C:\Program Files\Beringia\beringia.exe" --autostart"#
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
