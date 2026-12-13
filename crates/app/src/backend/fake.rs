// SPDX-License-Identifier: GPL-2.0-only
//! A backend that plays a script: `{"frames": [[event, ...], ...], "on": {"start": [[event, ...], ...]}}`. Each poll
//! gives the next frame; an action appends the frames listed under its name. Every action is kept in `acted`.
use std::collections::{HashMap, VecDeque};
use std::path::Path;

use serde::Deserialize;

use super::{Backend, Event};
use crate::model::Action;

#[derive(Deserialize)]
struct Script {
    #[serde(default)]
    frames: Vec<Vec<Event>>,
    #[serde(default)]
    on: HashMap<String, Vec<Vec<Event>>>,
}

#[derive(Default)]
pub struct FakeBackend {
    frames: VecDeque<Vec<Event>>,
    on: HashMap<String, Vec<Vec<Event>>>,
    pub acted: Vec<Action>,
}

impl FakeBackend {
    pub fn from_script(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::from_json(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        let s: Script = serde_json::from_str(text).map_err(|e| e.to_string())?;
        Ok(FakeBackend {
            frames: s.frames.into(),
            on: s.on,
            acted: Vec::new(),
        })
    }

    /// Nothing more to play.
    pub fn idle(&self) -> bool {
        self.frames.is_empty()
    }
}

impl Backend for FakeBackend {
    fn poll(&mut self) -> Vec<Event> {
        self.frames.pop_front().unwrap_or_default()
    }

    fn act(&mut self, action: Action) {
        if let Some(frames) = self.on.get(action.name()) {
            self.frames.extend(frames.iter().cloned());
        }
        self.acted.push(action);
    }

    fn acted(&self) -> Vec<Action> {
        self.acted.clone()
    }
}
