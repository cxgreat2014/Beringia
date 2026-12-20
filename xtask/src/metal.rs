// SPDX-License-Identifier: GPL-2.0-or-later
//! `cargo xtask metal [STEP...]`: cross-build orchestration for `XnuCpuMetal.bundle` (x86_64 macOS on Linux),
//! replacing `gpu/cpu-metal/scripts/{fetch-sources,build-m2v,build-llvm,build-vkloader,build-lavapipe,build-bundle}.sh`
//! (ADR 0015 step 8).
//!
//! Steps:
//! - `fetch`: fetch pinned `metal2vulkan`, `Vulkan-Loader`, `llvm-project` 22.1.8, `mesa` 26.3.1 into `$BERINGIA_WORK/gpu/src`
//!   and apply `patches/metal2vulkan` + `patches/mesa-lavapipe` idempotently.
//! - `m2v`: build `crates/m2v-bridge` (`libxnu_m2v.dylib`) for `x86_64-apple-darwin` into `$BERINGIA_WORK/gpu/dist/m2v`.
//! - `llvm`: build LLVM 22 static libraries (X86) for `x86_64-apple-darwin` into `$BERINGIA_WORK/gpu/dist/llvm`.
//! - `vkloader`: build Khronos Vulkan-Loader (`libvulkan.1.dylib`) into `$BERINGIA_WORK/gpu/dist/vulkan-loader`.
//! - `lavapipe`: build Mesa lavapipe (`libvulkan_lvp.dylib`) via Meson into `$BERINGIA_WORK/gpu/dist/lavapipe`.
//! - `bundle`: assemble `$BERINGIA_WORK/gpu/dist/XnuCpuMetal.bundle` (rebuilding `m2v` if `crates/m2v-bridge` is newer).
//! - `all` (or no arguments): `fetch`, `llvm` (if not cached), `m2v`, `vkloader`, `lavapipe`, `bundle`.
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::SystemTime;

use beringia_core::Env;

const DARWIN: &str = "x86_64-apple-darwin";
const M2V_REV: &str = "d9236a8a11d3b90a1aa27b54e2d74d3891c4d2e5";
const VKLOADER_REV: &str = "fa218055ff4948b159f31d43f800c808a13d51df";
const LLVM_URL: &str =
    "https://github.com/llvm/llvm-project/releases/download/llvmorg-22.1.8/llvm-project-22.1.8.src.tar.xz";
const LLVM_SHA: &str = "922f1817a0df7b1489272d18134ee0087a8b068828f87ac63b9861b1a9965888";
const MESA_URL: &str = "https://archive.mesa3d.org/mesa-26.3.1.tar.xz";
const MESA_SHA: &str = "4e4e438eac7b840a9383988cbb7c08dad8041da544b9319fc26d319fa7348961";

const IOGPU_TBD: &str = "\
--- !tapi-tbd
tbd-version:     4
targets:         [ x86_64-macos ]
install-name:    '/System/Library/PrivateFrameworks/IOGPU.framework/Versions/A/IOGPU'
exports:
  - targets:         [ x86_64-macos ]
    objc-classes:    [ IOGPUMetalDevice ]
...
";

pub fn run(root: &Path, args: &[String]) -> i32 {
    match try_run(root, args) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("xtask metal: {e}");
            1
        }
    }
}

struct Ctx {
    root: PathBuf,
    work: PathBuf,
    build: PathBuf,
    sdk: String,
    toolchain: String,
}

impl Ctx {
    fn load(root: &Path) -> Result<Self, String> {
        let e = Env::load(root).map_err(|e| e.to_string())?;
        let get = |k: &str| {
            e.get(k)
                .map(str::to_string)
                .ok_or_else(|| format!("{k} is not set (scripts/lib/env.sh)"))
        };
        Ok(Ctx {
            root: root.to_path_buf(),
            work: PathBuf::from(get("BERINGIA_WORK")?),
            build: PathBuf::from(get("BERINGIA_BUILD")?),
            sdk: get("BERINGIA_SDK")?,
            toolchain: e.get("BERINGIA_TOOLCHAIN").unwrap_or("").to_string(),
        })
    }

    fn gpu(&self) -> PathBuf {
        self.work.join("gpu")
    }

    fn scripts(&self) -> PathBuf {
        self.root.join("gpu/cpu-metal/scripts")
    }

    fn otool(&self) -> Result<PathBuf, String> {
        if !self.toolchain.is_empty() {
            let p = Path::new(&self.toolchain).join("toolchain/bin/x86_64-apple-darwin-otool");
            if p.is_file() {
                return Ok(p);
            }
        }
        for c in ["llvm-otool-21", "llvm-otool"] {
            if let Some(p) = which(c) {
                return Ok(p);
            }
        }
        Err("no x86_64-apple-darwin-otool or llvm-otool-21 found".into())
    }

    fn nm(&self) -> Result<PathBuf, String> {
        if let Ok(v) = std::env::var("BERINGIA_HOST_NM") {
            if !v.is_empty() {
                return Ok(PathBuf::from(v));
            }
        }
        for c in ["llvm-nm-21", "llvm-nm"] {
            if let Some(p) = which(c) {
                return Ok(p);
            }
        }
        Err("llvm-nm-21 is missing (Debian/Ubuntu: llvm-21; or set BERINGIA_HOST_NM)".into())
    }
}

fn which(bin: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let p = dir.join(bin);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn run_cmd(what: &str, cmd: &mut Command) -> Result<(), String> {
    match cmd.status() {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("{what}: {s}")),
        Err(e) => Err(format!("{what}: {e}")),
    }
}

fn try_run(root: &Path, args: &[String]) -> Result<(), String> {
    let ctx = Ctx::load(root)?;
    let steps: Vec<&str> = if args.is_empty() {
        vec!["all"]
    } else {
        args.iter().map(String::as_str).collect()
    };
    for step in steps {
        match step {
            "fetch" => fetch_sources(&ctx)?,
            "m2v" => build_m2v(&ctx)?,
            "llvm" => build_llvm(&ctx)?,
            "vkloader" => build_vkloader(&ctx)?,
            "lavapipe" => build_lavapipe(&ctx)?,
            "bundle" => build_bundle(&ctx)?,
            "all" => {
                fetch_sources(&ctx)?;
                if !ctx.gpu().join("dist/llvm/bin/llvm-config").is_file() {
                    build_llvm(&ctx)?;
                }
                build_m2v(&ctx)?;
                build_vkloader(&ctx)?;
                build_lavapipe(&ctx)?;
                build_bundle(&ctx)?;
            }
            other => {
                return Err(format!(
                    "unknown metal step: {other} (known: fetch, m2v, llvm, vkloader, lavapipe, bundle, all)"
                ));
            }
        }
    }
    Ok(())
}

fn git_at(dir: &Path, url: &str, rev: &str) -> Result<(), String> {
    if !dir.join(".git").is_dir() {
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        run_cmd(
            "git init",
            Command::new("git").args(["-C"]).arg(dir).args(["init", "-q"]),
        )?;
        run_cmd(
            "git remote add",
            Command::new("git")
                .args(["-C"])
                .arg(dir)
                .args(["remote", "add", "origin", url]),
        )?;
    }
    let head = Command::new("git")
        .args(["-C"])
        .arg(dir)
        .args(["rev-parse", "-q", "--verify", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    if head.as_deref() != Some(rev) {
        let mut fetched = false;
        for attempt in 1..=4 {
            let s = Command::new("git")
                .args(["-C"])
                .arg(dir)
                .args(["fetch", "-q", "--depth", "1", "origin", rev])
                .status();
            if matches!(s, Ok(st) if st.success()) {
                fetched = true;
                break;
            }
            if attempt < 4 {
                std::thread::sleep(std::time::Duration::from_secs(attempt * 5));
            }
        }
        if !fetched {
            return Err(format!("git fetch {url} {rev} failed"));
        }
        run_cmd(
            "git checkout",
            Command::new("git").args(["-C"]).arg(dir).args(["checkout", "-q", rev]),
        )?;
    }
    println!("{} at {rev}", dir.display());
    Ok(())
}

fn apply_patches(dir: &Path, patch_dir: &Path) -> Result<(), String> {
    if !patch_dir.is_dir() {
        return Err(format!("no {}", patch_dir.display()));
    }
    let mut patches: Vec<PathBuf> = fs::read_dir(patch_dir)
        .map_err(|e| format!("{}: {e}", patch_dir.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "patch"))
        .collect();
    patches.sort();
    for p in patches {
        let name = p.file_name().unwrap().to_string_lossy();
        let file = fs::File::open(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        let already = Command::new("patch")
            .args(["-d"])
            .arg(dir)
            .args(["-p1", "--dry-run", "-R", "-s", "-f"])
            .stdin(file)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if already {
            println!("patch already applied: {name}");
        } else {
            println!("applying {name} to {}", dir.display());
            let file = fs::File::open(&p).map_err(|e| format!("{}: {e}", p.display()))?;
            run_cmd(
                &format!("patch {name}"),
                Command::new("patch")
                    .args(["-d"])
                    .arg(dir)
                    .args(["-p1", "-s", "-f"])
                    .stdin(file),
            )?;
        }
    }
    Ok(())
}

fn sha_ok(file: &Path, expected: &str) -> bool {
    let input = format!("{expected}  {}\n", file.display());
    let Ok(mut child) = Command::new("sha256sum")
        .args(["-c", "--quiet", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write;
        let _ = stdin.write_all(input.as_bytes());
    }
    child.wait().is_ok_and(|s| s.success())
}

fn fetch_tarball(url: &str, dest: &Path, sha: &str) -> Result<(), String> {
    if sha_ok(dest, sha) {
        return Ok(());
    }
    for attempt in 1..=6u64 {
        if attempt >= 4 {
            let _ = fs::remove_file(dest);
        }
        let ok = Command::new("curl")
            .args(["-fsSL", "-C", "-", "-o"])
            .arg(dest)
            .arg(url)
            .status()
            .is_ok_and(|s| s.success());
        if ok && sha_ok(dest, sha) {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_secs(attempt * 5));
    }
    let _ = fs::remove_file(dest);
    Err(format!("{url}: download failed or checksum mismatch"))
}

fn untar(tarball: &Path, dest: &Path) -> Result<(), String> {
    let tmp = PathBuf::from(format!("{}.tmp", dest.display()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let res = run_cmd(
        "tar",
        Command::new("tar")
            .arg("-C")
            .arg(&tmp)
            .args(["--strip-components=1", "-xf"])
            .arg(tarball),
    );
    if let Err(e) = res {
        let _ = fs::remove_dir_all(&tmp);
        return Err(e);
    }
    fs::rename(&tmp, dest).map_err(|e| format!("{} -> {}: {e}", tmp.display(), dest.display()))?;
    Ok(())
}

fn fetch_sources(ctx: &Ctx) -> Result<(), String> {
    let src = ctx.gpu().join("src");
    let build = ctx.gpu().join("build");
    fs::create_dir_all(&src).map_err(|e| format!("{}: {e}", src.display()))?;
    fs::create_dir_all(&build).map_err(|e| format!("{}: {e}", build.display()))?;

    git_at(
        &src.join("metal2vulkan"),
        "https://github.com/steelbrain/metal2vulkan.git",
        M2V_REV,
    )?;
    git_at(
        &src.join("Vulkan-Loader"),
        "https://github.com/KhronosGroup/Vulkan-Loader.git",
        VKLOADER_REV,
    )?;
    let llvm_dir = src.join("llvm-project");
    if !llvm_dir.is_dir() {
        let tar = build.join("llvm-project-22.1.8.src.tar.xz");
        fetch_tarball(LLVM_URL, &tar, LLVM_SHA)?;
        untar(&tar, &llvm_dir)?;
    }
    println!("llvm-project 22.1.8");
    let mesa_dir = src.join("mesa");
    if !mesa_dir.is_dir() {
        let tar = build.join("mesa-26.3.1.tar.xz");
        fetch_tarball(MESA_URL, &tar, MESA_SHA)?;
        untar(&tar, &mesa_dir)?;
    }
    apply_patches(&src.join("metal2vulkan"), &ctx.root.join("patches/metal2vulkan"))?;
    apply_patches(&mesa_dir, &ctx.root.join("patches/mesa-lavapipe"))?;
    println!("sources ready in {}", src.display());
    Ok(())
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("{}: {e}", dst.display()))?;
    for entry in fs::read_dir(src)
        .map_err(|e| format!("{}: {e}", src.display()))?
        .flatten()
    {
        let from = entry.path();
        let name = entry.file_name();
        if name == "target" {
            continue;
        }
        let to = dst.join(&name);
        let ft = entry.file_type().map_err(|e| format!("{}: {e}", from.display()))?;
        if ft.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else {
            fs::copy(&from, &to).map_err(|e| format!("{} -> {}: {e}", from.display(), to.display()))?;
        }
    }
    Ok(())
}

fn build_m2v(ctx: &Ctx) -> Result<(), String> {
    let src = ctx.gpu().join("src");
    if !src.join("metal2vulkan").is_dir() {
        return Err("run `cargo xtask metal fetch` first".into());
    }
    let dist = ctx.gpu().join("dist/m2v");
    let staged = src.join("m2v-bridge");
    fs::create_dir_all(dist.join("lib")).map_err(|e| format!("{}: {e}", dist.display()))?;
    fs::create_dir_all(dist.join("include")).map_err(|e| format!("{}: {e}", dist.display()))?;
    copy_dir_recursive(&ctx.root.join("crates/m2v-bridge"), &staged)?;

    let cc = ctx.scripts().join("darwin-cc");
    let cxx = ctx.scripts().join("darwin-c++");
    let ar = std::env::var("BERINGIA_HOST_AR").unwrap_or_else(|_| "llvm-ar-21".into());
    let toolchain = std::env::var("BERINGIA_RUST_TOOLCHAIN").unwrap_or_else(|_| "stable".into());
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());

    run_cmd(
        "cargo build m2v-bridge",
        Command::new(cargo)
            .args([
                "build",
                "--manifest-path",
                &staged.join("Cargo.toml").to_string_lossy(),
                "--release",
                "--target",
                DARWIN,
            ])
            .env("BERINGIA_SDK", &ctx.sdk)
            .env("SDKROOT", &ctx.sdk)
            .env("RUSTUP_TOOLCHAIN", &toolchain)
            .env("CARGO_TARGET_X86_64_APPLE_DARWIN_LINKER", &cc)
            .env(
                "CARGO_TARGET_X86_64_APPLE_DARWIN_RUSTFLAGS",
                "-C link-arg=-Wl,-install_name,@rpath/libxnu_m2v.dylib",
            )
            .env("CC_x86_64_apple_darwin", &cc)
            .env("CXX_x86_64_apple_darwin", &cxx)
            .env("AR_x86_64_apple_darwin", &ar)
            .env("MACOSX_DEPLOYMENT_TARGET", "26.0"),
    )?;

    let built_lib = staged.join("target").join(DARWIN).join("release/libxnu_m2v.dylib");
    let dst_lib = dist.join("lib/libxnu_m2v.dylib");
    fs::copy(&built_lib, &dst_lib).map_err(|e| format!("{} -> {}: {e}", built_lib.display(), dst_lib.display()))?;
    let hdr_src = ctx.root.join("crates/m2v-bridge/include/xnu_m2v.h");
    let hdr_dst = dist.join("include/xnu_m2v.h");
    fs::copy(&hdr_src, &hdr_dst).map_err(|e| format!("{} -> {}: {e}", hdr_src.display(), hdr_dst.display()))?;

    let nm = ctx.nm()?;
    let out = Command::new(&nm)
        .args(["-gU"])
        .arg(&dst_lib)
        .output()
        .map_err(|e| format!("nm: {e}"))?;
    if !out.status.success() {
        return Err(format!("{} -gU failed", nm.display()));
    }
    let syms = String::from_utf8_lossy(&out.stdout);
    for req in [
        "_xm2v_texture_display_readback",
        "_xm2v_texture_display_upload_register",
    ] {
        if !syms.lines().any(|l| l.ends_with(req)) {
            return Err(format!("{}: export {req} is missing", dst_lib.display()));
        }
    }
    println!("==> built {}", dst_lib.display());
    Ok(())
}

fn build_llvm(ctx: &Ctx) -> Result<(), String> {
    let src = ctx.gpu().join("src/llvm-project");
    if !src.join("llvm").is_dir() {
        return Err("run `cargo xtask metal fetch` first".into());
    }
    let build = ctx.gpu().join("build/llvm-darwin");
    let prefix = ctx.gpu().join("dist/llvm");
    let jobs = std::env::var("BERINGIA_JOBS").unwrap_or_else(|_| "12".into());
    if !build.join("build.ninja").is_file() {
        run_cmd(
            "cmake llvm",
            Command::new("cmake")
                .args(["-G", "Ninja", "-S"])
                .arg(src.join("llvm"))
                .arg("-B")
                .arg(&build)
                .arg(format!(
                    "-DCMAKE_TOOLCHAIN_FILE={}",
                    ctx.scripts().join("darwin.cmake").display()
                ))
                .arg("-DCMAKE_BUILD_TYPE=Release")
                .arg(format!("-DCMAKE_INSTALL_PREFIX={}", prefix.display()))
                .args([
                    "-DLLVM_TARGETS_TO_BUILD=X86",
                    "-DLLVM_DEFAULT_TARGET_TRIPLE=x86_64-apple-macos26.0",
                    "-DLLVM_HOST_TRIPLE=x86_64-apple-macos26.0",
                    "-DLLVM_ENABLE_PROJECTS=",
                    "-DLLVM_ENABLE_RUNTIMES=",
                    "-DLLVM_BUILD_TOOLS=OFF",
                    "-DLLVM_INCLUDE_TESTS=OFF",
                    "-DLLVM_INCLUDE_EXAMPLES=OFF",
                    "-DLLVM_INCLUDE_BENCHMARKS=OFF",
                    "-DLLVM_INCLUDE_DOCS=OFF",
                    "-DLLVM_ENABLE_ZLIB=OFF",
                    "-DLLVM_ENABLE_ZSTD=OFF",
                    "-DLLVM_ENABLE_LIBXML2=OFF",
                    "-DLLVM_ENABLE_TERMINFO=OFF",
                    "-DLLVM_ENABLE_LIBEDIT=OFF",
                    "-DLLVM_ENABLE_LIBPFM=OFF",
                    "-DLLVM_ENABLE_RTTI=ON",
                    "-DLLVM_BUILD_LLVM_DYLIB=OFF",
                    "-DLLVM_ENABLE_ASSERTIONS=OFF",
                    "-DCROSS_TOOLCHAIN_FLAGS_NATIVE=-DCMAKE_C_COMPILER=clang-21;-DCMAKE_CXX_COMPILER=clang++-21",
                ])
                .env("BERINGIA_SDK", &ctx.sdk),
        )?;
    }
    run_cmd(
        "ninja llvm",
        Command::new("nice")
            .args(["-n", "15", "ninja", "-C"])
            .arg(&build)
            .arg(format!("-j{jobs}"))
            .env("BERINGIA_SDK", &ctx.sdk),
    )?;
    run_cmd(
        "ninja install llvm",
        Command::new("ninja")
            .arg("-C")
            .arg(&build)
            .arg("install")
            .stdout(Stdio::null())
            .env("BERINGIA_SDK", &ctx.sdk),
    )?;
    run_cmd(
        "ninja NativeLLVMConfig",
        Command::new("nice")
            .args(["-n", "15", "ninja", "-C"])
            .arg(&build)
            .arg(format!("-j{jobs}"))
            .arg("NativeLLVMConfig")
            .stdout(Stdio::null())
            .env("BERINGIA_SDK", &ctx.sdk),
    )?;
    let bin = prefix.join("bin");
    fs::create_dir_all(&bin).map_err(|e| format!("{}: {e}", bin.display()))?;
    let native_cfg = bin.join("llvm-config-native");
    fs::copy(build.join("NATIVE/bin/llvm-config"), &native_cfg)
        .map_err(|e| format!("{}: {e}", native_cfg.display()))?;
    fs::set_permissions(&native_cfg, fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("chmod {}: {e}", native_cfg.display()))?;
    let wrapper = bin.join("llvm-config");
    fs::write(
        &wrapper,
        "#!/bin/sh\n\
         out=$(\"$(dirname \"$0\")/llvm-config-native\" \"$@\") || exit $?\n\
         case \" $* \" in\n\
         *\" --system-libs \"*) printf '%s\\n' \"$out\" |\n\
         \tawk '{ n = 0; for (i = 1; i <= NF; i++) if ($i !~ /^-l(rt|dl|zstd|xml2|z)$/) printf \"%s%s\", (n++ ? \" \" : \"\"), $i; print \"\" }' ;;\n\
         *) printf '%s\\n' \"$out\" ;;\n\
         esac\n",
    )
    .map_err(|e| format!("{}: {e}", wrapper.display()))?;
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("chmod {}: {e}", wrapper.display()))?;
    println!("==> LLVM for x86_64 macOS in {}", prefix.display());
    Ok(())
}

fn build_vkloader(ctx: &Ctx) -> Result<(), String> {
    let src = ctx.gpu().join("src/Vulkan-Loader");
    if !src.is_dir() {
        return Err("run `cargo xtask metal fetch` first".into());
    }
    let build = ctx.gpu().join("build/vkloader-darwin");
    let prefix = ctx.gpu().join("dist/vulkan-loader");
    let jobs = std::env::var("BERINGIA_JOBS").unwrap_or_else(|_| "4".into());
    if !build.join("build.ninja").is_file() {
        run_cmd(
            "cmake vkloader",
            Command::new("cmake")
                .args(["-G", "Ninja", "-S"])
                .arg(&src)
                .arg("-B")
                .arg(&build)
                .arg(format!(
                    "-DCMAKE_TOOLCHAIN_FILE={}",
                    ctx.scripts().join("darwin.cmake").display()
                ))
                .arg("-DCMAKE_BUILD_TYPE=Release")
                .arg(format!("-DCMAKE_INSTALL_PREFIX={}", prefix.display()))
                .args([
                    "-DUPDATE_DEPS=ON",
                    "-DBUILD_TESTS=OFF",
                    "-DBUILD_WERROR=OFF",
                    "-DCMAKE_INSTALL_NAME_DIR=@rpath",
                    "-DCMAKE_BUILD_WITH_INSTALL_NAME_DIR=ON",
                ])
                .env("BERINGIA_SDK", &ctx.sdk),
        )?;
    }
    run_cmd(
        "ninja vkloader",
        Command::new("nice")
            .args(["-n", "15", "ninja", "-C"])
            .arg(&build)
            .arg(format!("-j{jobs}"))
            .env("BERINGIA_SDK", &ctx.sdk),
    )?;
    run_cmd(
        "ninja install vkloader",
        Command::new("ninja")
            .arg("-C")
            .arg(&build)
            .arg("install")
            .stdout(Stdio::null())
            .env("BERINGIA_SDK", &ctx.sdk),
    )?;
    println!("==> Vulkan loader for x86_64 macOS in {}", prefix.display());
    Ok(())
}

fn build_lavapipe(ctx: &Ctx) -> Result<(), String> {
    let gpu = ctx.gpu();
    let src = gpu.join("src/mesa");
    let llvm = gpu.join("dist/llvm");
    if !src.is_dir() {
        return Err("run `cargo xtask metal fetch` first".into());
    }
    if !llvm.join("bin/llvm-config").is_file() {
        return Err("run `cargo xtask metal llvm` first".into());
    }
    let build = gpu.join("build/mesa-lvp");
    let prefix = gpu.join("dist/lavapipe");
    let venv = gpu.join("build/pyvenv");
    let jobs = std::env::var("BERINGIA_JOBS").unwrap_or_else(|_| "4".into());
    if !venv.join("bin/meson").is_file() {
        run_cmd(
            "python3 -m venv",
            Command::new("python3").args(["-m", "venv"]).arg(&venv),
        )?;
        run_cmd(
            "pip install meson",
            Command::new(venv.join("bin/pip")).args(["install", "-q", "meson>=1.5", "mako", "pyyaml", "packaging"]),
        )?;
    }
    let tools = gpu.join("build/darwin-tools");
    fs::create_dir_all(&tools).map_err(|e| format!("{}: {e}", tools.display()))?;
    let _ = fs::remove_file(tools.join("install_name_tool"));
    let _ = std::os::unix::fs::symlink("/usr/bin/llvm-install-name-tool-21", tools.join("install_name_tool"));
    let _ = fs::remove_file(tools.join("otool"));
    let _ = std::os::unix::fs::symlink("/usr/bin/llvm-otool-21", tools.join("otool"));

    let path = format!(
        "{}:{}:{}",
        tools.display(),
        venv.join("bin").display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let cross = gpu.join("build/darwin-x86_64.cross");
    let cross_text = format!(
        "[binaries]\n\
         c = '{cc}'\n\
         cpp = '{cxx}'\n\
         objc = '{cc}'\n\
         objcpp = '{cxx}'\n\
         ar = '/usr/bin/llvm-ar-21'\n\
         strip = '/usr/bin/llvm-strip-21'\n\
         llvm-config = '{llvm_cfg}'\n\
         pkg-config = '/bin/false'\n\n\
         [properties]\n\
         needs_exe_wrapper = true\n\n\
         [host_machine]\n\
         system = 'darwin'\n\
         subsystem = 'macos'\n\
         kernel = 'xnu'\n\
         cpu_family = 'x86_64'\n\
         cpu = 'x86_64'\n\
         endian = 'little'\n",
        cc = ctx.scripts().join("darwin-cc").display(),
        cxx = ctx.scripts().join("darwin-c++").display(),
        llvm_cfg = llvm.join("bin/llvm-config").display(),
    );
    fs::write(&cross, cross_text).map_err(|e| format!("{}: {e}", cross.display()))?;

    if !build.join("build.ninja").is_file() {
        run_cmd(
            "meson setup",
            Command::new(venv.join("bin/meson"))
                .arg("setup")
                .arg(&build)
                .arg(&src)
                .arg("--cross-file")
                .arg(&cross)
                .arg(format!("--prefix={}", prefix.display()))
                .args([
                    "--buildtype=release",
                    "-Dcpp_rtti=false",
                    "-Dplatforms=",
                    "-Dgallium-drivers=llvmpipe",
                    "-Dvulkan-drivers=swrast",
                    "-Dglx=disabled",
                    "-Degl=disabled",
                    "-Dgbm=disabled",
                    "-Dopengl=false",
                    "-Dgles1=disabled",
                    "-Dgles2=disabled",
                    "-Dllvm=enabled",
                    "-Dshared-llvm=disabled",
                    "-Dzstd=disabled",
                    "-Dxmlconfig=disabled",
                    "-Dexpat=disabled",
                    "-Dshader-cache=enabled",
                    "-Dshader-cache-max-size=256M",
                    "-Dvideo-codecs=",
                    "-Dvalgrind=disabled",
                    "-Dlibunwind=disabled",
                    "-Dbuild-tests=false",
                ])
                .env("PATH", &path)
                .env("BERINGIA_SDK", &ctx.sdk),
        )?;
    }
    run_cmd(
        "ninja lavapipe",
        Command::new("nice")
            .args(["-n", "15", "ninja", "-C"])
            .arg(&build)
            .arg(format!("-j{jobs}"))
            .env("PATH", &path)
            .env("BERINGIA_SDK", &ctx.sdk),
    )?;
    run_cmd(
        "ninja install lavapipe",
        Command::new("ninja")
            .arg("-C")
            .arg(&build)
            .arg("install")
            .stdout(Stdio::null())
            .env("PATH", &path)
            .env("BERINGIA_SDK", &ctx.sdk),
    )?;
    // Keep the build tree's dylib (ad-hoc signed with @rpath/libvulkan_lvp.dylib).
    fs::copy(
        build.join("src/gallium/targets/lavapipe/libvulkan_lvp.dylib"),
        prefix.join("lib/libvulkan_lvp.dylib"),
    )
    .map_err(|e| format!("copy libvulkan_lvp.dylib: {e}"))?;
    println!("==> lavapipe for x86_64 macOS in {}", prefix.display());
    Ok(())
}

fn dir_has_newer_file(dir: &Path, than: SystemTime) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for e in entries.flatten() {
        let p = e.path();
        if e.file_name() == "target" {
            continue;
        }
        let Ok(ft) = e.file_type() else {
            continue;
        };
        if ft.is_dir() {
            if dir_has_newer_file(&p, than) {
                return true;
            }
        } else if let Ok(meta) = fs::metadata(&p) {
            if let Ok(mtime) = meta.modified() {
                if mtime > than {
                    return true;
                }
            }
        }
    }
    false
}

fn icd_json(lib_path: &str) -> String {
    format!(
        "{{\n    \"ICD\": {{\n        \"api_version\": \"1.4.363\",\n        \"library_arch\": \"64\",\n        \
         \"library_path\": \"{lib_path}\"\n    }},\n    \"file_format_version\": \"1.0.1\"\n}}\n"
    )
}

fn build_bundle(ctx: &Ctx) -> Result<(), String> {
    let gpu = ctx.gpu();
    let dist = gpu.join("dist");
    let bundle = dist.join("XnuCpuMetal.bundle");
    let tmp = gpu.join("build/bundle");

    // Rebuild the bridge whenever crates/m2v-bridge is newer than the built dylib.
    let m2v = dist.join("m2v/lib/libxnu_m2v.dylib");
    if let Ok(meta) = fs::metadata(&m2v) {
        if let Ok(mtime) = meta.modified() {
            if dir_has_newer_file(&ctx.root.join("crates/m2v-bridge"), mtime) {
                println!(
                    "==> crates/m2v-bridge is newer than {}: building it first",
                    m2v.display()
                );
                build_m2v(ctx)?;
            }
        }
    }

    let libs = [
        ("libxnu_m2v.dylib", dist.join("m2v/lib/libxnu_m2v.dylib")),
        ("libvulkan.1.dylib", dist.join("vulkan-loader/lib/libvulkan.1.dylib")),
        ("libvulkan_lvp.dylib", dist.join("lavapipe/lib/libvulkan_lvp.dylib")),
    ];
    for (_, path) in &libs {
        if !path.is_file() {
            return Err(format!(
                "missing {} (run `cargo xtask metal all` first)",
                path.display()
            ));
        }
    }

    let _ = fs::remove_dir_all(&bundle);
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(bundle.join("Contents/MacOS")).map_err(|e| format!("{}: {e}", bundle.display()))?;
    fs::create_dir_all(bundle.join("Contents/Frameworks")).map_err(|e| format!("{}: {e}", bundle.display()))?;
    fs::create_dir_all(bundle.join("Contents/Resources/vulkan/icd.d"))
        .map_err(|e| format!("{}: {e}", bundle.display()))?;
    fs::create_dir_all(tmp.join("stubs/IOGPU.framework")).map_err(|e| format!("{}: {e}", tmp.display()))?;

    let rust_plugin_manifest = ctx.root.join("crates/metal-plugin/Cargo.toml");
    let plist_src = if rust_plugin_manifest.is_file() {
        ctx.root.join("crates/metal-plugin/Info.plist")
    } else {
        ctx.root.join("native/macos/metal-plugin/Info.plist")
    };
    let plist_dst = bundle.join("Contents/Info.plist");
    fs::copy(&plist_src, &plist_dst).map_err(|e| format!("{} -> {}: {e}", plist_src.display(), plist_dst.display()))?;
    plist::Value::from_file(&plist_dst).map_err(|e| format!("invalid {}: {e}", plist_dst.display()))?;

    // 1. Copy libraries and verify @rpath install name + ad-hoc signature.
    let otool = ctx.otool()?;
    for (name, src) in &libs {
        let dst = bundle.join("Contents/Frameworks").join(name);
        let canon = fs::canonicalize(src).unwrap_or_else(|_| src.clone());
        fs::copy(&canon, &dst).map_err(|e| format!("{} -> {}: {e}", canon.display(), dst.display()))?;
        let d_out = Command::new(&otool)
            .args(["-D"])
            .arg(&dst)
            .output()
            .map_err(|e| format!("otool -D: {e}"))?;
        let id = String::from_utf8_lossy(&d_out.stdout)
            .lines()
            .last()
            .unwrap_or("")
            .trim()
            .to_string();
        if id != format!("@rpath/{name}") {
            return Err(format!("{name}: install name is '{id}', expected '@rpath/{name}'"));
        }
        let l_out = Command::new(&otool)
            .args(["-l"])
            .arg(&dst)
            .output()
            .map_err(|e| format!("otool -l: {e}"))?;
        if !String::from_utf8_lossy(&l_out.stdout).contains("LC_CODE_SIGNATURE") {
            return Err(format!("{name}: not signed"));
        }
    }

    // 2. Relocatable ICD manifests.
    fs::write(
        bundle.join("Contents/Resources/lvp_icd.x86_64.json"),
        icd_json("../Frameworks/libvulkan_lvp.dylib"),
    )
    .map_err(|e| format!("write lvp_icd: {e}"))?;
    fs::write(
        bundle.join("Contents/Resources/vulkan/icd.d/lvp_icd.x86_64.json"),
        icd_json("../../../Frameworks/libvulkan_lvp.dylib"),
    )
    .map_err(|e| format!("write icd.d/lvp_icd: {e}"))?;

    // 3. IOGPU.tbd stub + build and link XnuCpuMetal bundle binary.
    fs::write(tmp.join("stubs/IOGPU.framework/IOGPU.tbd"), IOGPU_TBD).map_err(|e| format!("write IOGPU.tbd: {e}"))?;

    let out_bin = bundle.join("Contents/MacOS/XnuCpuMetal");
    let perf_default = std::env::var("BERINGIA_XCM_PERF_DEFAULT").is_ok_and(|v| !v.is_empty());
    let flush_default = std::env::var("BERINGIA_XCM_FLUSH_TRACE_DEFAULT").is_ok_and(|v| !v.is_empty());

    if rust_plugin_manifest.is_file() {
        let target = ctx.build.join("target");
        let cc = ctx.scripts().join("darwin-cc");
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let mut features: Vec<&str> = Vec::new();
        if perf_default {
            features.push("perf-default");
        }
        if flush_default {
            features.push("flush-trace-default");
        }
        let mut cmd = Command::new(&cargo);
        cmd.args([
            "build",
            "--locked",
            "--release",
            "--target",
            DARWIN,
            "-p",
            "beringia-metal-plugin",
            "--lib",
        ]);
        if !features.is_empty() {
            cmd.arg("--features").arg(features.join(","));
        }
        cmd.env("CARGO_TARGET_DIR", &target)
            .env("CARGO_TARGET_X86_64_APPLE_DARWIN_LINKER", &cc)
            .env("BERINGIA_SDK", &ctx.sdk)
            .env("SDKROOT", &ctx.sdk)
            .env("MACOSX_DEPLOYMENT_TARGET", "26.0")
            .current_dir(&ctx.root);
        run_cmd("cargo build beringia-metal-plugin", &mut cmd)?;

        let archive = target.join(DARWIN).join("release/libberingia_metal_plugin.a");
        run_cmd(
            "darwin-cc -bundle XnuCpuMetal",
            Command::new(&cc)
                .arg("-bundle")
                .arg(format!("-Wl,-force_load,{}", archive.display()))
                .arg(format!("-L{}", bundle.join("Contents/Frameworks").display()))
                .arg("-lxnu_m2v")
                .arg("-Wl,-rpath,@loader_path/../Frameworks")
                .arg("-Wl,-adhoc_codesign")
                .arg(format!("-F{}", tmp.join("stubs").display()))
                .args([
                    "-framework",
                    "IOGPU",
                    "-framework",
                    "Foundation",
                    "-framework",
                    "Metal",
                    "-framework",
                    "IOKit",
                    "-framework",
                    "IOSurface",
                    "-o",
                ])
                .arg(&out_bin)
                .env("BERINGIA_SDK", &ctx.sdk)
                .env("SDKROOT", &ctx.sdk)
                .env("MACOSX_DEPLOYMENT_TARGET", "26.0")
                .current_dir(&ctx.root),
        )?;
    } else {
        let cxx = ctx.scripts().join("darwin-c++");
        let mut cmd = Command::new(&cxx);
        cmd.args([
            "-bundle",
            "-O2",
            "-std=c++20",
            "-fobjc-arc",
            "-x",
            "objective-c++",
            "-Wno-deprecated-declarations",
        ]);
        if perf_default {
            cmd.arg("-DXCM_PERF_DEFAULT=1");
        }
        if flush_default {
            cmd.arg("-DXCM_FLUSH_TRACE_DEFAULT=1");
        }
        cmd.arg(format!("-I{}", dist.join("m2v/include").display()))
            .arg(format!("-I{}", ctx.root.join("native/macos/metal-plugin").display()))
            .arg(ctx.root.join("native/macos/metal-plugin/XnuCpuMetalPlugin.mm"))
            .arg(format!("-L{}", bundle.join("Contents/Frameworks").display()))
            .arg("-lxnu_m2v")
            .arg("-Wl,-rpath,@loader_path/../Frameworks")
            .arg("-Wl,-adhoc_codesign")
            .arg(format!("-F{}", tmp.join("stubs").display()))
            .args([
                "-framework",
                "IOGPU",
                "-framework",
                "Foundation",
                "-framework",
                "Metal",
                "-framework",
                "IOKit",
                "-framework",
                "IOSurface",
                "-o",
            ])
            .arg(&out_bin)
            .env("BERINGIA_SDK", &ctx.sdk)
            .env("SDKROOT", &ctx.sdk)
            .env("MACOSX_DEPLOYMENT_TARGET", "26.0")
            .current_dir(&ctx.root);
        run_cmd("darwin-c++ -bundle XnuCpuMetal", &mut cmd)?;
    }

    println!("==> built {}", bundle.display());
    Ok(())
}
