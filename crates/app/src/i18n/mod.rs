// SPDX-License-Identifier: GPL-2.0-only
//! Every string the window shows, in 简体中文 and English: one struct, so a string missing in one language does not
//! compile.
mod en;
mod zh;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Lang {
    #[default]
    Zh,
    En,
}

pub struct Strings {
    pub close: &'static str,
    pub minimise: &'static str,
    pub zoom: &'static str,
    pub nav_overview: &'static str,
    pub nav_settings: &'static str,
    pub nav_storage: &'static str,
    pub nav_updates: &'static str,
    pub nav_queue: &'static str,
}

pub fn t(lang: Lang) -> &'static Strings {
    match lang {
        Lang::Zh => &zh::STRINGS,
        Lang::En => &en::STRINGS,
    }
}
