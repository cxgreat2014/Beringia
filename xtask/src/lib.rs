// SPDX-License-Identifier: GPL-2.0-only
//! The tasks of `cargo xtask` that tests also reach.
pub mod bindings;
pub mod check;
pub mod clean;
pub mod deploy;
pub mod docs;
pub mod e2e;
pub mod gpud;
pub mod icons;
pub mod ioaf2_aux;
pub mod macos;
pub mod metal;
pub mod power_e2e;
pub mod release;
pub mod route_c_docs;
pub mod route_c_e2e;
pub mod tree_inventory;
pub mod windows;

/// The registry's directories for the tree at `root`: BERINGIA_WORK, BERINGIA_BUILD and BERINGIA_GPUD_OUT by the
/// rules `beringia env` applies (the caller's environment first, then local.env, the configuration and the defaults).
pub fn artifact_paths(root: &std::path::Path) -> Result<beringia_artifacts::Paths, String> {
    let env = beringia_core::Env::load(root).map_err(|e| e.to_string())?;
    let work = env.path("BERINGIA_WORK").map_err(|e| e.to_string())?;
    let build = env.build().map_err(|e| e.to_string())?;
    Ok(beringia_artifacts::Paths::new(
        root,
        &work,
        &build,
        env.get("BERINGIA_GPUD_OUT"),
    ))
}
