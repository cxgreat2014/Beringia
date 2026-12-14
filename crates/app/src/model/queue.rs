// SPDX-License-Identifier: GPL-2.0-only
//! r0's run queue, shown in developer mode only (`runq.sh list`).
use serde::Deserialize;

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Job {
    pub id: String,
    pub name: String,
    pub sub: String,
    #[serde(default)]
    pub progress: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Queue {
    pub paused: bool,
    #[serde(default)]
    pub running: Option<Job>,
    #[serde(default)]
    pub waiting: Vec<Job>,
    /// (what, when)
    #[serde(default)]
    pub events: Vec<(String, String)>,
}
