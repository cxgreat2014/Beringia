// SPDX-License-Identifier: GPL-2.0-only
//! `cargo xtask artifacts`: the registry's command line, with the old tools' output and exit status.
//!
//! ```text
//! cargo xtask artifacts [--list | --gate NAME | --order NAME...] [--json]       the names (was artifacts.py)
//! cargo xtask artifacts build [NAME...] [--gate NAME | --names a,b] [--dry-run]   build with provenance (build_artifacts.py)
//! cargo xtask artifacts check (--gate NAME | --need a,b | --all) [--json]         freshness (check_artifacts.py)
//! cargo xtask artifacts manifest write|check NAME                                 one manifest (manifest.py)
//! cargo xtask artifacts provenance                                                route-c-e2e's lines (e2e_provenance.py)
//! ```
//!
//! Every command takes `--registry PATH`, a JSON registry the tests give. BERINGIA_WORK, BERINGIA_BUILD and
//! BERINGIA_GPUD_OUT come from the rules `beringia env` applies (the caller's environment first), so no shell has
//! to source scripts/lib/env.sh first.
use std::io::Write;
use std::path::{Path, PathBuf};

use clap::{ArgGroup, Parser};

use crate::{manifest, py, registry, Paths};

/// What a command needs from its caller: the tree it belongs to and the directories of this invocation.
pub struct Ctx<'a> {
    /// The repository the registry's sources are read from: xtask's own tree.
    pub root: PathBuf,
    /// BERINGIA_WORK, BERINGIA_BUILD and BERINGIA_GPUD_OUT for `root` (asked only by the commands that need them).
    pub paths: &'a dyn Fn() -> Result<Paths, String>,
}

fn clap_exit(e: clap::Error, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let text = e.render().to_string();
    if e.use_stderr() {
        let _ = write!(err, "{text}");
        2
    } else {
        let _ = write!(out, "{text}");
        0
    }
}

fn parse<T: Parser>(name: &str, args: &[String]) -> Result<T, clap::Error> {
    T::try_parse_from(std::iter::once(name.to_string()).chain(args.iter().cloned()))
}

fn split_names(list: &str) -> Vec<String> {
    list.split(',')
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(String::from)
        .collect()
}

/// `cargo xtask artifacts ARGS`; returns the exit status.
pub fn main(args: &[String], ctx: &Ctx, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    match args.first().map(String::as_str) {
        Some("build") => build_main(&args[1..], ctx, out, err),
        Some("check") => check_main(&args[1..], ctx, out, err),
        Some("manifest") => manifest_main(&args[1..], ctx, out, err),
        Some("provenance") => provenance_main(&args[1..], ctx, out, err),
        _ => list_main(args, out, err),
    }
}

#[derive(Parser)]
#[command(
    name = "cargo xtask artifacts",
    args_override_self = true,
    about = "the Beringia artifact registry"
)]
struct ListArgs {
    /// the artifact names (the default)
    #[arg(long)]
    list: bool,
    /// the artifacts one gate needs, in dependency order
    #[arg(long)]
    gate: Option<String>,
    /// names in dependency order
    #[arg(long, num_args = 1.., value_name = "NAME")]
    order: Vec<String>,
    /// print a JSON array
    #[arg(long)]
    json: bool,
    /// a JSON registry override (tests)
    #[arg(long, value_name = "PATH")]
    registry: Option<String>,
}

fn json_list(names: &[String]) -> String {
    let q: Vec<String> = names.iter().map(|n| py::quote(n)).collect();
    format!("[{}]", q.join(", "))
}

fn list_main(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let a: ListArgs = match parse("cargo xtask artifacts", args) {
        Ok(a) => a,
        Err(e) => return clap_exit(e, out, err),
    };
    let names = registry::load(a.registry.as_deref()).and_then(|r| {
        if let Some(g) = &a.gate {
            registry::order(&registry::gate(g)?, &r)
        } else if !a.order.is_empty() {
            registry::order(&a.order, &r)
        } else {
            Ok(r.names())
        }
    });
    match names {
        Err(e) => {
            let _ = writeln!(err, "artifacts: {e}");
            2
        }
        Ok(names) => {
            let _ = writeln!(out, "{}", if a.json { json_list(&names) } else { names.join("\n") });
            0
        }
    }
}

#[derive(Parser)]
#[command(
    name = "cargo xtask artifacts build",
    args_override_self = true,
    about = "build artifacts with provenance",
    group(ArgGroup::new("choice").args(["gate", "names_option"]))
)]
struct BuildArgs {
    /// artifact names
    #[arg(value_name = "NAME")]
    names: Vec<String>,
    #[arg(long, value_name = "NAME")]
    gate: Option<String>,
    #[arg(long = "names", value_name = "a,b")]
    names_option: Option<String>,
    /// print the artifact names
    #[arg(long)]
    list: bool,
    #[arg(long)]
    dry_run: bool,
    /// a JSON registry override (tests)
    #[arg(long, value_name = "PATH")]
    registry: Option<String>,
    /// the tree to build from (tests; default: this tree)
    #[arg(long, value_name = "PATH")]
    repo: Option<String>,
}

fn build_main(args: &[String], ctx: &Ctx, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let a: BuildArgs = match parse("cargo xtask artifacts build", args) {
        Ok(a) => a,
        Err(e) => return clap_exit(e, out, err),
    };
    let fail = |err: &mut dyn Write, e: String| {
        let _ = writeln!(err, "build: {e}");
        2
    };
    let r = match registry::load(a.registry.as_deref()) {
        Ok(r) => r,
        Err(e) => return fail(err, e),
    };
    if a.list {
        let _ = writeln!(out, "{}", r.names().join("\n"));
        return 0;
    }
    let names = if let Some(g) = &a.gate {
        match registry::gate(g) {
            Ok(n) => n,
            Err(e) => return fail(err, e),
        }
    } else {
        let mut n = a.names.clone();
        n.extend(a.names_option.as_deref().map(split_names).unwrap_or_default());
        if n.is_empty() {
            let e = clap::Error::raw(
                clap::error::ErrorKind::MissingRequiredArgument,
                "one of --gate/--names or a NAME is required\n",
            );
            let _ = writeln!(err, "{}", e.render().to_string().trim_end());
            return 2;
        }
        n
    };
    let mut p = match (ctx.paths)() {
        Ok(p) => p,
        Err(e) => return fail(err, e),
    };
    if let Some(repo) = &a.repo {
        p.repo = PathBuf::from(repo);
    }
    match crate::build(&names, &p, &r, a.dry_run, out, err) {
        Ok(rc) => rc,
        Err(e) => fail(err, e),
    }
}

#[derive(Parser)]
#[command(
    name = "cargo xtask artifacts check",
    args_override_self = true,
    about = "check artifact freshness",
    group(ArgGroup::new("choice").required(true).args(["gate", "need", "all"]))
)]
struct CheckArgs {
    #[arg(long, value_name = "NAME")]
    gate: Option<String>,
    #[arg(long, value_name = "a,b")]
    need: Option<String>,
    #[arg(long)]
    all: bool,
    #[arg(long)]
    json: bool,
    /// a JSON registry override (tests)
    #[arg(long, value_name = "PATH")]
    registry: Option<String>,
}

/// The check's JSON: `{"ok": ..., "errors": [{"artifact": ..., "error": ..., "fix": ...}]}`.
pub fn check_json(errors: &[(String, String)]) -> String {
    let items: Vec<String> = errors
        .iter()
        .map(|(a, e)| {
            format!(
                "{{\"artifact\": {}, \"error\": {}, \"fix\": {}}}",
                py::quote(a),
                py::quote(e),
                py::quote(&crate::fix(a))
            )
        })
        .collect();
    format!(
        "{{\"ok\": {}, \"errors\": [{}]}}",
        if errors.is_empty() { "true" } else { "false" },
        items.join(", ")
    )
}

fn check_main(args: &[String], ctx: &Ctx, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let a: CheckArgs = match parse("cargo xtask artifacts check", args) {
        Ok(a) => a,
        Err(e) => return clap_exit(e, out, err),
    };
    if manifest::release_tree(&ctx.root) {
        // its prebuilt artifacts are the release's own commit's: xtask release built them and --check checked them;
        // there is no tree to compare them with
        let commit = manifest::release_commit(&ctx.root);
        let commit = if commit.is_empty() { "?".into() } else { commit };
        let _ = writeln!(
            out,
            "artifacts: a release's runtime (commit {commit}): its prebuilt artifacts are that commit's"
        );
        return 0;
    }
    let result = (|| {
        let p = (ctx.paths)()?;
        let r = registry::load(a.registry.as_deref())?;
        let names = if let Some(g) = &a.gate {
            registry::gate(g)?
        } else if let Some(n) = &a.need {
            split_names(n)
        } else {
            r.names()
        };
        let errors = crate::check(&names, &p, &r)?;
        Ok::<_, String>((names, errors))
    })();
    let (names, errors) = match result {
        Ok(x) => x,
        Err(e) => {
            let _ = writeln!(err, "check: {e}");
            return 2;
        }
    };
    if a.json {
        let _ = writeln!(out, "{}", check_json(&errors));
    } else if !errors.is_empty() {
        for (artifact, error) in &errors {
            let _ = writeln!(err, "STALE {artifact}: {error}");
            let _ = writeln!(err, "fix: {}", crate::fix(artifact));
        }
    } else {
        let _ = writeln!(out, "OK {} artifacts", names.len());
    }
    if errors.is_empty() {
        0
    } else {
        2
    }
}

#[derive(Parser)]
#[command(
    name = "cargo xtask artifacts manifest",
    about = "write or check an artifact manifest"
)]
struct ManifestArgs {
    #[command(subcommand)]
    command: ManifestCommand,
}

#[derive(clap::Subcommand)]
enum ManifestCommand {
    Write(ManifestTarget),
    Check(ManifestTarget),
}

#[derive(clap::Args)]
#[command(args_override_self = true)]
struct ManifestTarget {
    artifact: String,
    /// a JSON registry override (tests)
    #[arg(long, value_name = "PATH")]
    registry: Option<String>,
}

fn manifest_main(args: &[String], ctx: &Ctx, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let a: ManifestArgs = match parse("cargo xtask artifacts manifest", args) {
        Ok(a) => a,
        Err(e) => return clap_exit(e, out, err),
    };
    let (write, t) = match &a.command {
        ManifestCommand::Write(t) => (true, t),
        ManifestCommand::Check(t) => (false, t),
    };
    enum Done {
        Written(PathBuf),
        Checked(Vec<String>),
    }
    let result = (|| {
        let p = (ctx.paths)()?;
        let r = registry::load(t.registry.as_deref())?;
        let artifact = r
            .get(&t.artifact)
            .ok_or_else(|| format!("unknown artifact: {}", t.artifact))?;
        if write {
            manifest::write(artifact, &p, &r).map(Done::Written)
        } else {
            manifest::check(artifact, &p, &r).map(Done::Checked)
        }
    })();
    match result {
        Err(e) => {
            let _ = writeln!(err, "manifest: {e}");
            2
        }
        Ok(Done::Written(path)) => {
            let _ = writeln!(out, "{}", path.display());
            0
        }
        Ok(Done::Checked(errors)) if errors.is_empty() => {
            let _ = writeln!(out, "OK {}", t.artifact);
            0
        }
        Ok(Done::Checked(errors)) => {
            for e in &errors {
                let _ = writeln!(err, "STALE {}: {e}", t.artifact);
            }
            let _ = writeln!(err, "fix: {}", crate::fix(&t.artifact));
            2
        }
    }
}

/// The artifacts whose binaries the stages of `cargo xtask route-c-e2e` (xtask::route_c_e2e) consume, and which of
/// their outputs it names.
const CONSUMED: [&str; 2] = ["gpud", "windows"];

/// The repository's commit and dirty state, and the sha256 of the binaries route-c-e2e's stages consume:
/// beringia-gpud (cargo xtask gpud) and the Windows side (cargo xtask windows).
pub fn provenance(p: &Paths, out: &mut dyn Write) -> Result<(), String> {
    let git = manifest::git_info(&p.repo)?;
    let _ = writeln!(out, "commit={}", git.commit);
    let _ = writeln!(out, "git_dirty={}", u8::from(git.dirty));
    let r = registry::builtin();
    for name in CONSUMED {
        let a = r.get(name).expect("built-in");
        let dir = manifest::manifest_dir(a, p)?;
        let outputs: Vec<String> = if name == "gpud" {
            vec!["beringia-gpud".into()]
        } else {
            a.outputs.clone()
        };
        for o in outputs {
            let path = py::join(&dir, &o);
            if Path::new(&path).is_file() {
                let digest = manifest::sha256_file(Path::new(&path)).map_err(|e| format!("{path}: {e}"))?;
                let _ = writeln!(out, "artifact={path}:{digest}");
            }
        }
    }
    Ok(())
}

#[derive(Parser)]
#[command(
    name = "cargo xtask artifacts provenance",
    about = "provenance of the binaries route-c-e2e's stages consume"
)]
struct ProvenanceArgs {}

fn provenance_main(args: &[String], ctx: &Ctx, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    if let Err(e) = parse::<ProvenanceArgs>("cargo xtask artifacts provenance", args) {
        return clap_exit(e, out, err);
    }
    match (ctx.paths)().and_then(|p| provenance(&p, out)) {
        Ok(()) => 0,
        Err(e) => {
            let _ = writeln!(err, "provenance: {e}");
            2
        }
    }
}
