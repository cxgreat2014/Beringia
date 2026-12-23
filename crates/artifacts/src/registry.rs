// SPDX-License-Identifier: GPL-2.0-only
//! The registry: the single source of truth for what is built, from what, into which manifest directory, and which
//! artifacts each real gate needs (was tools/build/artifacts.py).
//!
//! Every path is a template over {repo}, {work} (BERINGIA_WORK), {build} (BERINGIA_BUILD) and {gpud_out}
//! (BERINGIA_GPUD_OUT, beringia-gpud's directory); a builder may also use {manifest_dir}, which resolves to the
//! artifact's own manifest directory. Outputs are relative to that directory; sources are relative to the repository.
use std::fmt;
use std::path::{Path, PathBuf};

use serde::de::{Deserializer, MapAccess, Visitor};
use serde::Deserialize;

use crate::py;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Artifact {
    pub name: String,
    pub builder: Vec<String>,
    pub outputs: Vec<String>,
    pub sources: Vec<String>,
    pub manifest_dir: String,
    pub deps: Vec<String>,
}

/// The artifacts in their registry's order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Registry(pub Vec<Artifact>);

impl Registry {
    pub fn get(&self, name: &str) -> Option<&Artifact> {
        self.0.iter().find(|a| a.name == name)
    }

    pub fn names(&self) -> Vec<String> {
        self.0.iter().map(|a| a.name.clone()).collect()
    }
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

fn artifact(name: &str, builder: &[&str], outputs: &[&str], sources: &[&str], dir: &str, deps: &[&str]) -> Artifact {
    Artifact {
        name: name.into(),
        builder: s(builder),
        outputs: s(outputs),
        sources: s(sources),
        manifest_dir: dir.into(),
        deps: s(deps),
    }
}

/// The built-in registry.
pub fn builtin() -> Registry {
    Registry(vec![
        artifact(
            "cpu-bundle",
            &["cargo", "xtask", "metal", "bundle"],
            &["."],
            &[
                "crates/metal-plugin",
                "crates/m2v-bridge",
                "xtask/src/metal.rs",
                "gpu/cpu-metal/scripts/darwin-cc",
                "Cargo.toml",
                "Cargo.lock",
                "scripts/lib/env.sh",
            ],
            "{work}/gpu/dist/XnuCpuMetal.bundle",
            &[],
        ),
        artifact(
            "remote-client",
            &["bash", "gpu/dxg/scripts/build-remote-client.sh"],
            &["XnuCpuMetal.bundle", "libxnu_m2v.dylib", "macos/metaltest"],
            &[
                "gpu/dxg/scripts",
                "gpu/dxg/scripts/build-remote-client.sh",
                "patches/xnulinux",
                "gpu/dxg/src",
                "crates/m2v-bridge",
                "crates/guest-probes",
                "xtask/src/macos.rs",
                "Cargo.toml",
                "Cargo.lock",
                "native/include",
                "native/macos/kexts/BeringiaFramebuffer",
                "scripts/lib/env.sh",
            ],
            "{work}/gpu/dzn/remote-client",
            &["cpu-bundle"],
        ),
        artifact(
            "m2v-bridge",
            &["bash", "gpu/dxg/scripts/build-m2v-bridge.sh"],
            &["target/release/libxnu_m2v.so"],
            &[
                "crates/m2v-bridge",
                "patches/metal2vulkan",
                "gpu/dxg/scripts/build-m2v-bridge.sh",
                "gpu/dxg/scripts/test-m2v.sh",
                "gpu/dxg/scripts/test-m2v-remote.sh",
                "gpu/dxg/m2v-bridge.Cargo.lock",
                "gpu/dxg/metal2vulkan.Cargo.lock",
                "scripts/lib/env.sh",
            ],
            "{work}/gpu/dzn/m2v-bridge",
            &[],
        ),
        // crates/gpud compiles xnulinux's server with patches/xnulinux applied (xnulinux.sh); the C programs that drive
        // it link the loopback client (crates/gpud-loopclient) or the bridge (xtask/src/gpud.rs)
        artifact(
            "gpud",
            &["cargo", "xtask", "gpud"],
            &["beringia-gpud", "capture-ring-test", "capture-chain-test"],
            &[
                "crates/gpud",
                "crates/gpud-loopclient",
                "crates/guest-capture",
                "crates/wire",
                "crates/abi",
                "crates/core",
                "crates/shots",
                "xtask",
                "Cargo.toml",
                "Cargo.lock",
                "native/include",
                "native/linux/host/include",
                "tests/gpu/kmod",
                "crates/m2v-bridge/include",
                "gpu/dxg/scripts/xnulinux.sh",
                "patches/xnulinux",
                "scripts/lib/env.sh",
            ],
            "{gpud_out}",
            &["m2v-bridge"],
        ),
        // every program the display acceptance test writes into the run's disk (tests/acceptance/display-acceptance.sh:
        // windowlist, redwindow, capture-probe), beringia-capture, and the probe beringia demo chrome adds (cgprobe)
        artifact(
            "macos",
            &[
                "cargo",
                "xtask",
                "macos",
                "capture-probe",
                "redwindow",
                "beringia-capture",
                "windowlist",
                "rawimgpatch",
                "cgprobe",
            ],
            &[
                "capture-probe",
                "redwindow",
                "beringia-capture",
                "windowlist",
                "rawimgpatch",
                "cgprobe",
            ],
            &[
                "crates/guest-capture",
                "crates/guest-probes",
                "crates/abi",
                "xtask/src/macos.rs",
                "gpu/cpu-metal/scripts/darwin-cc",
                "Cargo.toml",
                "Cargo.lock",
                "native/include",
                "scripts/lib/env.sh",
            ],
            "{build}/tools/macos",
            &[],
        ),
        // macOS's sound card (crates/guest-audio): the desktop and the display acceptance test copy it into the run's
        // disk when it is there and go on without sound when it is not; a release ships it built
        artifact(
            "audio-hal",
            &["cargo", "xtask", "macos", "audio-hal"],
            &["BeringiaAudio.driver"],
            &[
                "crates/guest-audio",
                "crates/abi",
                "xtask/src/macos.rs",
                "gpu/cpu-metal/scripts/darwin-cc",
                "Cargo.toml",
                "Cargo.lock",
                "native/include",
                "scripts/lib/env.sh",
            ],
            "{build}/tools/audio",
            &[],
        ),
        // the console channel's daemon in macOS (crates/guest-chand): the desktop, beringia demo chrome and the
        // cryptex step write it into the disk; a release ships it built
        artifact(
            "chand",
            &["cargo", "xtask", "macos", "chand"],
            &["beringia-chand"],
            &[
                "crates/guest-chand",
                "crates/abi",
                "xtask/src/macos.rs",
                "gpu/cpu-metal/scripts/darwin-cc",
                "Cargo.toml",
                "Cargo.lock",
                "native/include",
                "scripts/lib/env.sh",
            ],
            "{build}/tools/beringia",
            &[],
        ),
        // BeringiaFS's mount helper in macOS (crates/guest-mount): beringia demo chrome writes it into the disk
        artifact(
            "fs-mount",
            &["cargo", "xtask", "macos", "fs-mount"],
            &["beringia-mount"],
            &[
                "crates/guest-mount",
                "crates/abi",
                "xtask/src/macos.rs",
                "gpu/cpu-metal/scripts/darwin-cc",
                "Cargo.toml",
                "Cargo.lock",
                "native/include",
                "scripts/lib/env.sh",
            ],
            "{build}/fs",
            &[],
        ),
        // the agent in macOS that the desktop's borderless and windows-only modes talk to (crates/displays-agent, for
        // x86_64-apple-darwin): beringia desktop writes it into the run's disk and refuses to start without it; a release
        // ships it built
        artifact(
            "displays-agent",
            &["cargo", "xtask", "macos", "displays-agent"],
            &["beringia-displays-agent"],
            &[
                "crates/displays-agent",
                "crates/displays",
                "xtask/src/macos.rs",
                "gpu/cpu-metal/scripts/darwin-cc",
                "Cargo.toml",
                "Cargo.lock",
            ],
            "{build}/macos",
            &[],
        ),
        // unified macOS guest agent packaged in BeringiaAgent.app (v0.3.0 / 6.2: replaces chand, fs-mount,
        // displays-agent, awake, nosaver with one binary + 2 launchd plists)
        artifact(
            "guest-agent",
            &["cargo", "xtask", "macos", "guest-agent"],
            &["beringia-agent"],
            &[
                "crates/guest-agent",
                "crates/guest-chand",
                "crates/guest-mount",
                "crates/displays-agent",
                "crates/displays",
                "crates/abi",
                "xtask/src/macos.rs",
                "gpu/cpu-metal/scripts/darwin-cc",
                "Cargo.toml",
                "Cargo.lock",
                "native/include",
            ],
            "{build}/agent",
            &[],
        ),
        // the desktop's window and the window surfaces (crates/windows), the relay (crates/relay), the formats they
        // read (crates/wire, crates/abi from native/include), the frame dump's format (crates/shots)
        artifact(
            "windows",
            &["cargo", "xtask", "windows"],
            &[
                "beringia-ui.exe",
                "beringia.exe",
                "beringiad.exe",
                "poke.exe",
                "beringia-relay",
            ],
            &[
                "crates/app",
                "crates/windows",
                "crates/cli",
                "crates/winhost",
                "crates/icon",
                "crates/relay",
                "crates/wire",
                "crates/abi",
                "crates/shots",
                "xtask",
                "Cargo.toml",
                "Cargo.lock",
                "native/include",
            ],
            "{build}/windows",
            &[],
        ),
    ])
}

/// Each real gate and the artifacts it needs.
pub const GATES: [(&str, &[&str]); 6] = [
    ("capture-probe", &["macos", "gpud"]),
    (
        "display-acceptance",
        &[
            "macos",
            "cpu-bundle",
            "remote-client",
            "gpud",
            "windows",
            "audio-hal",
            "chand",
            "displays-agent",
            "guest-agent",
        ],
    ),
    // tests/e2e/chrome-desktop.sh and tests/stress/desktop-30min.sh (beringia demo chrome)
    ("e2e", &["macos", "cpu-bundle", "audio-hal", "chand", "fs-mount"]),
    ("capture-agent", &["macos", "gpud", "windows"]),
    ("capture-presenter", &["macos", "gpud", "remote-client", "windows"]),
    ("capture-soak", &["macos", "gpud", "remote-client", "windows"]),
];

/// The artifacts a gate needs, or the error the tools print for an unknown one.
pub fn gate(name: &str) -> Result<Vec<String>, String> {
    match GATES.iter().find(|(g, _)| *g == name) {
        Some((_, names)) => Ok(s(names)),
        None => {
            let mut known: Vec<&str> = GATES.iter().map(|(g, _)| *g).collect();
            known.sort();
            Err(format!("unknown gate: {name} (known: {})", known.join(", ")))
        }
    }
}

#[derive(Deserialize)]
struct Spec {
    builder: Vec<String>,
    outputs: Vec<String>,
    sources: Vec<String>,
    manifest_dir: String,
    #[serde(default)]
    deps: Vec<String>,
}

struct Ordered(Vec<(String, Spec)>);

impl<'de> Deserialize<'de> for Ordered {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Ordered;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an object of artifacts")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<Ordered, A::Error> {
                let mut v: Vec<(String, Spec)> = Vec::new();
                while let Some((k, spec)) = m.next_entry::<String, Spec>()? {
                    // a repeated name keeps its first place and takes the last value, as a dict does
                    match v.iter_mut().find(|(n, _)| *n == k) {
                        Some(slot) => slot.1 = spec,
                        None => v.push((k, spec)),
                    }
                }
                Ok(Ordered(v))
            }
        }
        d.deserialize_map(V)
    }
}

/// The built-in registry, or a JSON override (the tests'): `{"name": {"builder": [...], "outputs": [...], "sources":
/// [...], "manifest_dir": "...", "deps": [...]}}` in its order.
pub fn load(path: Option<&str>) -> Result<Registry, String> {
    let Some(path) = path else { return Ok(builtin()) };
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    let raw: Ordered = serde_json::from_str(&text).map_err(|e| format!("{path}: {e}"))?;
    Ok(Registry(
        raw.0
            .into_iter()
            .map(|(name, spec)| Artifact {
                name,
                builder: spec.builder,
                outputs: spec.outputs,
                sources: spec.sources,
                manifest_dir: spec.manifest_dir,
                deps: spec.deps,
            })
            .collect(),
    ))
}

/// The names in dependency order; an unknown name or a cycle is an error.
pub fn order(names: &[String], registry: &Registry) -> Result<Vec<String>, String> {
    fn visit(
        name: &str,
        r: &Registry,
        seen: &mut Vec<String>,
        visiting: &mut Vec<String>,
        out: &mut Vec<String>,
    ) -> Result<(), String> {
        if seen.iter().any(|s| s == name) {
            return Ok(());
        }
        let a = r.get(name).ok_or_else(|| format!("unknown artifact: {name}"))?;
        if visiting.iter().any(|s| s == name) {
            return Err(format!("dependency cycle at: {name}"));
        }
        visiting.push(name.into());
        for dep in &a.deps {
            visit(dep, r, seen, visiting, out)?;
        }
        visiting.retain(|s| s != name);
        seen.push(name.into());
        out.push(name.into());
        Ok(())
    }
    let (mut seen, mut visiting, mut out) = (Vec::new(), Vec::new(), Vec::new());
    for n in names {
        visit(n, registry, &mut seen, &mut visiting, &mut out)?;
    }
    Ok(out)
}

/// The tree and the directories a template is expanded over.
#[derive(Clone, Debug)]
pub struct Paths {
    pub repo: PathBuf,
    pub work: PathBuf,
    pub build: PathBuf,
    /// beringia-gpud's directory: BERINGIA_GPUD_OUT, else `<build>/gpud` (env.sh's default).
    pub gpud_out: PathBuf,
}

impl Paths {
    /// `gpud_out` is BERINGIA_GPUD_OUT when set and not empty, else `<build>/gpud`.
    pub fn new(repo: &Path, work: &Path, build: &Path, gpud_out: Option<&str>) -> Paths {
        Paths {
            repo: repo.into(),
            work: work.into(),
            build: build.into(),
            gpud_out: match gpud_out {
                Some(v) if !v.is_empty() => PathBuf::from(v),
                _ => build.join("gpud"),
            },
        }
    }

    /// A registry template expanded ({repo} {work} {build} {gpud_out}, and {manifest_dir} when given).
    pub fn resolve(&self, template: &str, manifest_dir: Option<&str>) -> Result<String, String> {
        let value = |k: &str| -> Option<String> {
            let p = match k {
                "repo" => &self.repo,
                "work" => &self.work,
                "build" => &self.build,
                "gpud_out" => &self.gpud_out,
                "manifest_dir" => return manifest_dir.map(String::from),
                _ => return None,
            };
            Some(py::norm(&p.to_string_lossy()))
        };
        let mut out = String::new();
        let mut rest = template;
        while let Some(i) = rest.find(['{', '}']) {
            out.push_str(&rest[..i]);
            let c = rest.as_bytes()[i];
            let after = &rest[i + 1..];
            if after.as_bytes().first() == Some(&c) {
                out.push(c as char);
                rest = &after[1..];
            } else if c == b'{' {
                let end = after.find('}').ok_or_else(|| format!("bad template: {template}"))?;
                let key = &after[..end];
                out.push_str(&value(key).ok_or_else(|| format!("unknown template key: {key} in {template}"))?);
                rest = &after[end + 1..];
            } else {
                return Err(format!("bad template: {template}"));
            }
        }
        out.push_str(rest);
        Ok(py::norm(&out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order_puts_dependencies_first() {
        let r = builtin();
        assert_eq!(
            order(&gate("display-acceptance").unwrap(), &r).unwrap(),
            vec![
                "macos",
                "cpu-bundle",
                "remote-client",
                "m2v-bridge",
                "gpud",
                "windows",
                "audio-hal",
                "chand",
                "displays-agent",
                "guest-agent"
            ]
        );
        assert_eq!(order(&s(&["nope"]), &r).unwrap_err(), "unknown artifact: nope");
        assert!(gate("x")
            .unwrap_err()
            .starts_with("unknown gate: x (known: capture-agent, capture-presenter,"));
    }

    #[test]
    fn cycles_are_refused() {
        let mut r = builtin();
        r.0[2].deps = vec!["gpud".into()];
        assert_eq!(order(&s(&["gpud"]), &r).unwrap_err(), "dependency cycle at: gpud");
    }

    #[test]
    fn templates_expand() {
        let p = Paths::new(Path::new("/r"), Path::new("/w/"), Path::new("/b"), None);
        assert_eq!(
            p.resolve("{work}/gpu/dist/X.bundle", None).unwrap(),
            "/w/gpu/dist/X.bundle"
        );
        assert_eq!(p.resolve("{gpud_out}", None).unwrap(), "/b/gpud");
        assert_eq!(p.resolve("{manifest_dir}/x", Some("/m")).unwrap(), "/m/x");
        assert_eq!(p.resolve("a{{b}}", None).unwrap(), "a{b}");
        assert!(p.resolve("{nope}", None).is_err());
        let q = Paths::new(Path::new("/r"), Path::new("/w"), Path::new("/b"), Some("/g"));
        assert_eq!(q.resolve("{gpud_out}", None).unwrap(), "/g");
    }
}
