// SPDX-License-Identifier: GPL-2.0-only
//! The first-run install as the window shows it: its stages, each with its last line. A line has the shape of
//! `beringia setup --json`'s (the last stage is that command; its steps are the stage's messages).
use serde::Deserialize;

/// The stages, in the order they are done (backend/install.rs `run`). The key comes before the long stages: a
/// panel closed during them goes on without asking for it again.
pub const STAGES: [&str; 6] = ["runtime.fetch", "runtime.import", "memory", "key", "downloads", "setup"];

/// Each stage's share of the whole, by the time it takes: the downloads (19.5 GB) and setup (half an hour) are
/// nearly all of it.
const WEIGHTS: [f32; 6] = [0.03, 0.02, 0.01, 0.0, 0.34, 0.60];

/// One line of the install: the stage, its state ("running", "done", "skipped", "failed", or "paused" for the
/// downloads the user stopped for now), how far it is (0..1) and what it says.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Line {
    pub stage: String,
    pub state: String,
    #[serde(default)]
    pub progress: f32,
    #[serde(default)]
    pub message: String,
}

impl Line {
    pub fn new(stage: &str, state: &str, progress: f32, message: impl Into<String>) -> Line {
        Line {
            stage: stage.into(),
            state: state.into(),
            progress,
            message: message.into(),
        }
    }
    pub fn over(&self) -> bool {
        self.state == "done" || self.state == "skipped"
    }
}

/// What Windows says about the machine before anything of Beringia's is on it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Host {
    /// wsl.exe is there and says its version
    pub wsl: bool,
    /// the panel's distribution exists
    pub distro: bool,
    /// WSL's kernel, as `uname -r` names it
    #[serde(default)]
    pub kernel: Option<String>,
    /// what .wslconfig reserves for macOS now
    #[serde(default)]
    pub reserved_gib: u32,
    /// the PC's memory
    #[serde(default)]
    pub memory_gb: u32,
    /// the distribution the panel installs into and addresses
    #[serde(default = "runtime_name")]
    pub name: String,
    /// the distribution was just removed from WSL by this panel
    #[serde(default)]
    pub removed: bool,
}

fn runtime_name() -> String {
    "Beringia".into()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Install {
    /// each stage's last line, in the order the stages began
    pub lines: Vec<Line>,
    /// Install was pressed and no line has ended it
    pub started: bool,
}

impl Install {
    pub fn apply(&mut self, l: Line) {
        if l.state == "failed" || l.state == "paused" || (l.stage == "setup" && l.state == "done") {
            self.started = false;
        }
        match self.lines.iter_mut().find(|x| x.stage == l.stage) {
            Some(x) => *x = l,
            None => self.lines.push(l),
        }
    }
    /// A new try: the old lines go (the stages done are skipped by the runner and say so again).
    pub fn begin(&mut self) {
        self.lines.clear();
        self.started = true;
    }
    pub fn line(&self, stage: &str) -> Option<&Line> {
        self.lines.iter().find(|l| l.stage == stage)
    }
    /// The stage under way (or the one that failed): the last line that is not done.
    pub fn current(&self) -> Option<&Line> {
        self.lines.iter().rev().find(|l| !l.over())
    }
    pub fn failed(&self) -> Option<&Line> {
        self.lines.iter().find(|l| l.state == "failed")
    }
    pub fn finished(&self) -> bool {
        self.line("setup").is_some_and(|l| l.state == "done")
    }
    /// The downloads were stopped for now (Pause): Continue goes on.
    pub fn paused(&self) -> bool {
        self.lines.iter().any(|l| l.state == "paused")
    }
    pub fn busy(&self) -> bool {
        (self.started || !self.lines.is_empty()) && self.failed().is_none() && !self.paused() && !self.finished()
    }
    /// How far the whole install is, 0..1.
    pub fn overall(&self) -> f32 {
        if self.finished() {
            return 1.0;
        }
        STAGES
            .iter()
            .zip(WEIGHTS)
            .map(|(s, w)| match self.line(s) {
                Some(l) if l.over() => w,
                Some(l) if l.state == "running" => w * l.progress.clamp(0.0, 1.0),
                _ => 0.0,
            })
            .sum()
    }
}
