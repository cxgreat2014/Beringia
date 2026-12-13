// SPDX-License-Identifier: GPL-2.0-only
//! 测试队列 (canvas: DevQueue), developer mode only: r0's run queue.
use egui::Ui;

use super::widgets::{self, Icon};
use crate::app::App;
use crate::i18n::t;
use crate::theme::Palette;

pub fn show(ui: &mut Ui, app: &mut App, p: &Palette) {
    let s = t(app.state.lang);
    let q = app.model.queue.clone().unwrap_or_default();
    widgets::text(
        ui,
        format!("{} · {} / {}", s.dev_mode, q.running.is_some() as u32, q.waiting.len()),
        13.0,
        p.text2,
    );
    ui.horizontal(|ui| {
        widgets::title(ui, s.queue_title, 26.0, p.text);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            widgets::capsule(ui, p, s.submit, true, true);
            widgets::capsule(ui, p, s.pause_queue, false, !q.paused);
        });
    });
    ui.add_space(8.0);
    widgets::titled_card(ui, p, s.q_running, None, |ui| match &q.running {
        Some(j) => widgets::row(ui, p, &j.name, Some(&j.sub), |ui| {
            widgets::text(ui, s.view, 12.0, p.link);
            widgets::text(ui, j.progress.as_deref().unwrap_or(""), 12.0, p.text2);
        }),
        None => {
            widgets::text(ui, s.q_empty, 12.0, p.text2);
        }
    });
    ui.add_space(10.0);
    ui.columns(2, |cols| {
        widgets::titled_card(&mut cols[0], p, s.q_waiting, None, |ui| {
            if q.waiting.is_empty() {
                widgets::text(ui, s.q_empty, 12.0, p.text2);
            }
            for (i, j) in q.waiting.iter().enumerate() {
                widgets::row(ui, p, &format!("{}  {}", i + 1, j.name), Some(&j.sub), |ui| {
                    widgets::icon_button(ui, p, Icon::Close, s.cancel_job, true);
                    widgets::icon_button(ui, p, Icon::Up, s.move_up, i > 0);
                });
            }
        });
        widgets::titled_card(&mut cols[1], p, s.q_events, None, |ui| {
            for (what, when) in &q.events {
                widgets::row(ui, p, what, None, |ui| {
                    widgets::text(ui, when, 11.0, p.text2);
                });
            }
        });
    });
}
