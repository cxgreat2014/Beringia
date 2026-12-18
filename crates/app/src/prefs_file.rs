// SPDX-License-Identifier: GPL-2.0-only
//! This program's own settings, kept between runs (G4): language, light or dark, the status pill, developer mode,
//! the update switches (G5).
//! A JSON file of beringia-ui.exe's own: `%APPDATA%\Beringia\prefs.json` (elsewhere `$XDG_CONFIG_HOME/beringia/
//! app-prefs.json`); `BERINGIA_PREFS` names another. The Mac's configuration is beringia's (`beringia config`),
//! not here.
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::app::AppState;
use crate::i18n::Lang;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// "zh" or "en"
    pub lang: String,
    /// "auto" (follow Windows), "light" or "dark"
    pub theme: String,
    pub dev_mode: bool,
    pub pill: bool,
    /// the update switches (None in a file from before G5: the defaults)
    pub updates: Option<crate::model::updates::Switches>,
    /// the first-run install's folder, and whether an install was begun and has not finished (never its key)
    pub install_dir: String,
    pub install_pending: bool,
    /// beringia has answered on this PC
    pub installed: bool,
}

impl Prefs {
    pub fn of(st: &AppState) -> Prefs {
        Prefs {
            lang: if st.lang == Lang::En { "en" } else { "zh" }.into(),
            theme: match st.theme_pin {
                None => "auto",
                Some(true) => "light",
                Some(false) => "dark",
            }
            .into(),
            dev_mode: st.dev_mode,
            pill: st.pill,
            updates: Some(st.update_switches),
            install_dir: st.install_form.dir.clone(),
            install_pending: st.install_pending,
            installed: st.installed,
        }
    }

    /// Into the window's state; what the file does not name keeps its default.
    pub fn apply(&self, st: &mut AppState) {
        st.lang = if self.lang == "en" { Lang::En } else { Lang::Zh };
        st.theme_pin = match self.theme.as_str() {
            "light" => Some(true),
            "dark" => Some(false),
            _ => None,
        };
        st.dev_mode = self.dev_mode;
        st.pill = self.pill;
        st.update_switches = self.updates.unwrap_or_default();
        st.install_form.dir = self.install_dir.clone();
        st.install_pending = self.install_pending;
        st.installed = self.installed;
    }
}

/// Where the settings are kept.
pub fn path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("BERINGIA_PREFS") {
        return Some(PathBuf::from(p));
    }
    if cfg!(windows) {
        return std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("Beringia").join("prefs.json"));
    }
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .map(|d| d.join("beringia").join("app-prefs.json"))
}

/// The kept settings; a missing or unreadable file gives the defaults (None).
pub fn load(path: &Path) -> Option<Prefs> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// Keep them: written beside and renamed over, so a crash leaves the old file or the new one.
pub fn save(path: &Path, p: &Prefs) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(p).map_err(std::io::Error::other)?)?;
    std::fs::rename(&tmp, path)
}
