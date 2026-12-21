// SPDX-License-Identifier: GPL-2.0-only
//! `cargo xtask bindings [--check]`: what is generated across the C/Rust line, so that each thing has one definition
//! (docs/adr/0015-rust-first-layout.md): Rust crates from C headers by bindgen (libclang), where the header is the
//! definition because C or C++ code on the other side uses it ([`BINDINGS`]); and C headers from Rust by cbindgen,
//! where Rust defines what C calls ([`CBINDINGS`]).
//! The output is formatted by bindgen itself (prettyplease), not by rustfmt, so that it is the same wherever it is
//! made; each crate keeps rustfmt off its generated module.
use bindgen::callbacks::{DeriveInfo, IntKind, ParseCallbacks};
use std::path::Path;

/// One generated module: its headers (under `include`), its output file, and what of another binding its headers use
/// (brought in with `use`, not generated twice).
pub struct Binding {
    pub name: &'static str,
    pub output: &'static str,
    pub include: &'static str,
    pub headers: &'static [&'static str],
    pub uses: Option<(&'static str, &'static str)>,
}

pub const BINDINGS: [Binding; 4] = [
    Binding {
        name: "abi",
        output: "crates/abi/src/generated.rs",
        include: "native/include",
        headers: &["beringia/abi.h", "beringia/bfs.h", "beringia/chan.h", "beringia/ctl.h"],
        uses: None,
    },
    Binding {
        name: "wire",
        output: "crates/wire/src/generated.rs",
        include: "native/include",
        headers: &[
            "beringia/ring.h",
            "beringia/display.h",
            "beringia/capture.h",
            "beringia/link2.h",
            "beringia/vail2.h",
            "beringia/gpu_dev.h",
            "beringia/gpu_loop.h",
        ],
        uses: Some(("beringia/abi.h", "beringia_abi")),
    },
    // the Metal bridge's C API, which beringia-gpud's serving process calls around server.c (its trace)
    Binding {
        name: "m2v",
        output: "crates/gpud/src/m2v.rs",
        include: "crates/m2v-bridge/include",
        headers: &["xnu_m2v.h"],
        uses: None,
    },
    // the same Metal bridge C API for crates/metal-plugin (XnuCpuMetal.bundle)
    Binding {
        name: "metal-plugin-m2v",
        output: "crates/metal-plugin/src/m2v.rs",
        include: "crates/m2v-bridge/include",
        headers: &["xnu_m2v.h"],
        uses: None,
    },
];

/// One C header generated from a Rust source file: the functions it exports to C.
pub struct CBinding {
    pub name: &'static str,
    pub source: &'static str,
    pub output: &'static str,
    pub guard: &'static str,
    pub license: &'static str,
    pub sys_includes: &'static [&'static str],
    /// Rust type names that C spells otherwise (a struct's tag).
    pub renames: &'static [(&'static str, &'static str)],
    /// Headers the declarations need (quoted includes), and Rust types they define, which C must not get twice.
    pub includes: &'static [&'static str],
    pub exclude: &'static [&'static str],
}

pub const CBINDINGS: [CBinding; 3] = [
    CBinding {
        name: "gpud-hooks",
        source: "crates/gpud/src/hooks.rs",
        output: "crates/gpud/c/hooks.h",
        guard: "BERINGIA_GPUD_HOOKS_H",
        license: "GPL-2.0-or-later",
        sys_includes: &["pthread.h", "stdbool.h", "stddef.h", "stdint.h", "sys/types.h"],
        renames: &[],
        includes: &["xnu_m2v.h"],
        exclude: &["Xm2vDevice", "Xm2vTexture"],
    },
    CBinding {
        name: "gpud-trace",
        source: "crates/gpud/src/trace.rs",
        output: "crates/gpud/c/trace.h",
        guard: "BERINGIA_GPUD_TRACE_H",
        license: "GPL-2.0-or-later",
        sys_includes: &["stdbool.h", "stddef.h", "stdint.h"],
        renames: &[],
        includes: &["xnu_m2v.h"],
        exclude: &[
            "Xm2vArgumentEncoder",
            "Xm2vBlitEncoder",
            "Xm2vBuffer",
            "Xm2vCommandBuffer",
            "Xm2vComputeEncoder",
            "Xm2vComputePipeline",
            "Xm2vConstant",
            "Xm2vDevice",
            "Xm2vFunction",
            "Xm2vLibrary",
            "Xm2vQueue",
            "Xm2vRenderEncoder",
            "Xm2vRenderPassDesc",
            "Xm2vRenderPipeline",
            "Xm2vRenderPipelineDesc",
            "Xm2vTexture",
            "Xm2vTextureDesc",
        ],
    },
    CBinding {
        name: "loopclient-hooks",
        source: "crates/gpud-loopclient/src/lib.rs",
        output: "crates/gpud-loopclient/c/hooks.h",
        guard: "BERINGIA_LOOPCLIENT_HOOKS_H",
        license: "GPL-2.0-or-later",
        sys_includes: &["stddef.h", "sys/socket.h", "sys/types.h"],
        renames: &[("sockaddr", "struct sockaddr")],
        includes: &[],
        exclude: &[],
    },
];

/// The C text of `b`'s exported functions.
pub fn generate_c(root: &Path, b: &CBinding) -> Result<String, String> {
    let config = cbindgen::Config {
        language: cbindgen::Language::C,
        header: Some(format!(
            "/* SPDX-License-Identifier: {} */\n/* @generated by `cargo xtask bindings` from {}: do not edit. */",
            b.license, b.source
        )),
        include_guard: Some(b.guard.to_string()),
        sys_includes: b.sys_includes.iter().map(|s| s.to_string()).collect(),
        includes: b.includes.iter().map(|s| s.to_string()).collect(),
        no_includes: true,
        documentation: true,
        usize_is_size_t: true,
        export: cbindgen::ExportConfig {
            rename: b.renames.iter().map(|(a, c)| (a.to_string(), c.to_string())).collect(),
            exclude: b.exclude.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        },
        ..Default::default()
    };
    let mut out = Vec::new();
    cbindgen::Builder::new()
        .with_config(config)
        .with_src(root.join(b.source))
        .generate()
        .map_err(|e| format!("cbindgen ({}): {e}", b.name))?
        .write(&mut out);
    String::from_utf8(out).map_err(|e| format!("cbindgen ({}): {e}", b.name))
}

/// The records that embed a type of another binding (abi.h's struct beringia_input_event): bindgen does not look into
/// a type it is not generating, so it cannot tell that they are plain data; they are, field for field.
const EMBEDS_ANOTHER: [&str; 2] = ["bgr_link2_input", "vail2_input"];

/// The headers have no negative constants: a macro libclang reads as negative is an unsigned 64-bit one that does not
/// fit i64's positive range (BERINGIA_KERNEL_BASE, 0xffffff8000000000ULL), and is given its C type, u64. The records
/// of [`EMBEDS_ANOTHER`] get the derives every other record has.
#[derive(Debug)]
struct Callbacks;

impl ParseCallbacks for Callbacks {
    fn int_macro(&self, _name: &str, value: i64) -> Option<IntKind> {
        (value < 0).then_some(IntKind::U64)
    }

    fn add_derives(&self, info: &DeriveInfo<'_>) -> Vec<String> {
        if EMBEDS_ANOTHER.contains(&info.name) {
            ["Debug", "Copy", "Clone"].map(String::from).to_vec()
        } else {
            Vec::new()
        }
    }
}

/// The Rust text of `b`'s headers under `root`, with their licenses and a do-not-edit line on top.
pub fn generate(root: &Path, b: &Binding) -> Result<String, String> {
    let include = root.join(b.include);
    let mut spdx: Vec<String> = Vec::new();
    for h in b.headers {
        let l = license(&include.join(h))?;
        if !spdx.contains(&l) {
            spdx.push(l);
        }
    }
    let mut contents = String::from("#include <stddef.h>\n#include <stdint.h>\n#include <linux/ioctl.h>\n");
    for h in b.headers {
        contents.push_str(&format!("#include \"{h}\"\n"));
    }
    let names: Vec<String> = b.headers.iter().map(|h| regex_escape(h)).collect();
    let mut builder = bindgen::Builder::default()
        .header_contents("beringia-bindings.h", &contents)
        .clang_arg(format!("-I{}", include.display()))
        .allowlist_file(format!(r".*/({})", names.join("|")))
        .use_core()
        .derive_default(true)
        .generate_comments(false)
        .layout_tests(true)
        .formatter(bindgen::Formatter::Prettyplease)
        .parse_callbacks(Box::new(Callbacks));
    if let Some((_, krate)) = b.uses {
        builder = builder
            .allowlist_recursively(false)
            .raw_line(format!("#[allow(unused_imports)]\nuse {krate}::*;"));
    }
    let bindings = builder.generate().map_err(|e| format!("bindgen ({}): {e}", b.name))?;
    let sources: Vec<String> = b.headers.iter().map(|h| format!("{}/{h}", b.include)).collect();
    Ok(format!(
        "// SPDX-License-Identifier: {}\n// @generated by `cargo xtask bindings` from {}: do not edit.\n{}",
        spdx.join(" AND "),
        sources.join(", "),
        bindings
    ))
}

fn regex_escape(s: &str) -> String {
    s.replace('.', r"\.")
}

/// The SPDX expression on a header's first line.
fn license(header: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(header).map_err(|e| format!("{}: {e}", header.display()))?;
    let line = text.lines().next().unwrap_or("");
    let expr = line
        .split("SPDX-License-Identifier:")
        .nth(1)
        .map(|s| s.trim().trim_end_matches("*/").trim().to_string())
        .filter(|s| !s.is_empty());
    expr.ok_or_else(|| format!("{}: no SPDX line first", header.display()))
}

/// Writes every binding and C binding, or with `check` only compares: 0 when all are current, 1 when one is not, 2
/// when one cannot be made.
pub fn run(root: &Path, check: bool) -> i32 {
    let mut made: Vec<(&str, Result<String, String>)> = Vec::new();
    for b in &BINDINGS {
        made.push((b.output, generate(root, b)));
    }
    for b in &CBINDINGS {
        made.push((b.output, generate_c(root, b)));
    }
    let mut rc = 0;
    for (output, text) in made {
        let text = match text {
            Ok(t) => t,
            Err(e) => {
                eprintln!("xtask bindings: {e}");
                return 2;
            }
        };
        let out = root.join(output);
        let current = std::fs::read_to_string(&out).unwrap_or_default() == text;
        if check {
            if !current {
                eprintln!("xtask bindings: {output} is stale: run cargo xtask bindings");
                rc = 1;
            }
            continue;
        }
        if !current {
            if let Err(e) = std::fs::write(&out, text) {
                eprintln!("xtask bindings: {}: {e}", out.display());
                return 2;
            }
            println!("wrote {output}");
        }
    }
    rc
}
