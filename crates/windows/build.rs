// SPDX-License-Identifier: GPL-2.0-only
//! beringia-windows.exe carries the programs' icon (crates/icon); its window classes load it (app.rs).
fn main() {
    beringia_icon::embed();
}
