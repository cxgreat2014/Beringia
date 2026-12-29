// SPDX-License-Identifier: GPL-2.0-only
//! The first-run install's own logic: what the host is, what a key is, and the order and ends of its stages.
use beringia_app::install::{enough, kernel_of, package_kernel, reserved_gib, Key, KeyProblem, NEED_FREE};

const ZH: &str = "WSL 版本: 3.0.5.0\r\n内核版本: 6.18.58.1-1\r\nWSLg 版本: 1.0.79\r\n";
const EN: &str = "WSL version: 2.4.13.0\r\nKernel version: 6.6.87.2-1\r\nWSLg version: 1.0.65\r\n";

#[test]
fn kernel_of_the_chinese_and_english_answers() {
    assert_eq!(kernel_of(ZH).as_deref(), Some("6.18.58.1-microsoft-standard-WSL2"));
    assert_eq!(kernel_of(EN).as_deref(), Some("6.6.87.2-microsoft-standard-WSL2"));
    // a full-width colon, as some translations write it
    assert_eq!(
        kernel_of("内核版本： 6.18.58.1-1\n").as_deref(),
        Some("6.18.58.1-microsoft-standard-WSL2")
    );
}

#[test]
fn kernel_of_an_old_wsl_is_none() {
    assert_eq!(kernel_of(""), None);
    assert_eq!(kernel_of("Invalid command line option: --version\r\n"), None);
}

#[test]
fn reserved_gib_adds_the_memmaps() {
    let c = "[wsl2]\nmemory=16GB\nkernelCommandLine=memmap=3G$0x20000000 memmap=5G$0x200000000 nopti\n";
    assert_eq!(reserved_gib(c), 8);
    assert_eq!(reserved_gib("[wsl2]\nmemory=16GB\n"), 0);
    assert_eq!(reserved_gib("# kernelCommandLine=memmap=3G$0x20000000\n"), 0);
    assert_eq!(
        reserved_gib("[wsl2]\r\nkernelCommandLine = memmap=2048M$0x20000000\r\n"),
        2
    );
}

#[test]
fn key_with_spaces_and_a_line_end_is_its_64_characters() {
    let raw = format!("{} {}\r\n", "a".repeat(32), "B".repeat(32));
    assert_eq!(Key::parse(&raw).unwrap().expose().len(), 64);
}

#[test]
fn key_of_63_is_refused_with_its_count() {
    assert_eq!(Key::parse(&"a".repeat(63)).unwrap_err(), KeyProblem::Length(63));
    assert_eq!(Key::parse("  \n").unwrap_err(), KeyProblem::Empty);
    assert_eq!(Key::parse(&"é".repeat(64)).unwrap_err(), KeyProblem::Characters);
}

#[test]
fn key_is_not_in_its_debug_text() {
    let k = Key::parse(&"q".repeat(64)).unwrap();
    assert!(!format!("{k:?}").contains("qqqq"));
}

#[test]
fn package_kernel_reads_the_name() {
    let n = "beringia-wsl-runtime-0.2.0-6.18.58.1.tar.zst";
    assert_eq!(package_kernel(n).as_deref(), Some("6.18.58.1-microsoft-standard-WSL2"));
    let legacy = "beringia-runtime-0.1.0-wsl6.18.58.1-microsoft-standard-WSL2.tar.zst";
    assert_eq!(
        package_kernel(legacy).as_deref(),
        Some("6.18.58.1-microsoft-standard-WSL2")
    );
    assert_eq!(package_kernel("ubuntu.tar.gz"), None);
}

#[test]
fn enough_says_what_is_missing() {
    assert_eq!(enough(NEED_FREE), Ok(()));
    assert_eq!(enough(NEED_FREE - 5), Err(5));
}

// --- the stages (backend/install.rs `run`) against a machine that is a script ---

use beringia_app::backend::install::{run, Host, Request, PAUSED};
use beringia_app::install::wsl_text;
use beringia_app::model::install::Line;
use std::cell::RefCell;
use std::path::{Path, PathBuf};

const K: &str = "6.18.58.1-microsoft-standard-WSL2";

struct Scripted {
    calls: RefCell<Vec<String>>,
    kernel: Option<String>,
    distro: bool,
    free: u64,
    reserved: u32,
    has_key: bool,
    /// the call that fails, and what it says
    fail: Option<(&'static str, &'static str)>,
}

impl Scripted {
    fn empty() -> Scripted {
        Scripted {
            calls: RefCell::new(Vec::new()),
            kernel: Some(K.into()),
            distro: false,
            free: 281 << 30,
            reserved: 0,
            has_key: false,
            fail: None,
        }
    }
    fn call(&self, name: &str) -> Result<(), String> {
        self.calls.borrow_mut().push(name.into());
        match self.fail {
            Some((n, why)) if n == name => Err(why.into()),
            _ => Ok(()),
        }
    }
    fn calls(&self) -> Vec<String> {
        self.calls.borrow().clone()
    }
}

impl Host for Scripted {
    fn kernel(&self) -> Option<String> {
        self.kernel.clone()
    }
    fn has_distro(&self, _: &str) -> bool {
        self.distro
    }
    fn free(&self, _: &Path) -> Result<u64, String> {
        Ok(self.free)
    }
    fn fetch_runtime(&self, kernel: &str, to: &Path, progress: &mut dyn FnMut(f32, String)) -> Result<PathBuf, String> {
        self.call("fetch_runtime")?;
        progress(0.5, "half".into());
        progress(0.5004, "half".into());
        Ok(to.join(format!("beringia-runtime-0.1.0-wsl{kernel}.tar.zst")))
    }
    fn import(&self, _: &str, _: &Path, package: &Path) -> Result<(), String> {
        self.call(&format!("import {}", package.file_name().unwrap().to_string_lossy()))
    }
    fn reserved_gib(&self) -> u32 {
        self.reserved
    }
    fn reserve(&self, _: &str, gib: u32) -> Result<(), String> {
        self.call(&format!("reserve {gib}"))
    }
    fn download(&self, dir: &Path, _: &mut dyn FnMut(f32, String)) -> Result<(PathBuf, PathBuf), String> {
        self.call("download")?;
        Ok((dir.join("kdk.dmg"), dir.join("update.zip")))
    }
    fn store_key(&self, _: &str, key: &Key) -> Result<(), String> {
        self.call(&format!("store_key {}", key.expose().len()))
    }
    fn has_key(&self, _: &str) -> bool {
        self.has_key
    }
    fn setup(&self, _: &str, kdk: &Path, update: &Path, line: &mut dyn FnMut(Line)) -> Result<(), String> {
        self.call(&format!(
            "setup {} {}",
            kdk.file_name().unwrap().to_string_lossy(),
            update.file_name().unwrap().to_string_lossy()
        ))?;
        line(Line::new("setup", "running", 0.45, "xnu.build: compiling"));
        Ok(())
    }
    fn ensure_system_disk(&self, _: &str, _: &Path) -> Result<(), String> {
        match self.fail {
            Some(("ensure_system_disk", why)) => Err(why.into()),
            _ => Ok(()),
        }
    }
}

fn request(key: bool) -> Request {
    Request {
        program_dir: None,
        add_to_path: false,
        dir: PathBuf::from("/x/Beringia 测试"),
        distro: "Beringia".into(),
        key: key.then(|| Key::parse(&"k".repeat(64)).unwrap()),
        package: None,
        reserve: true,
    }
}

fn go(req: &Request, host: &Scripted) -> (bool, Vec<Line>) {
    let mut lines = Vec::new();
    let ok = run(req, host, &mut |l| lines.push(l));
    (ok, lines)
}

/// each stage's last state, in order
fn ends(lines: &[Line]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for l in lines {
        match out.iter_mut().find(|x| x.0 == l.stage) {
            Some(x) => x.1 = l.state.clone(),
            None => out.push((l.stage.clone(), l.state.clone())),
        }
    }
    out
}

#[test]
fn the_stages_run_in_order_on_an_empty_machine() {
    let h = Scripted::empty();
    let (ok, lines) = go(&request(true), &h);
    assert!(ok);
    assert_eq!(
        h.calls(),
        [
            "fetch_runtime",
            &format!("import beringia-runtime-0.1.0-wsl{K}.tar.zst"),
            "reserve 8",
            "store_key 64",
            "download",
            "setup kdk.dmg update.zip"
        ]
    );
    let e = ends(&lines);
    assert_eq!(
        e.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(),
        beringia_app::model::install::STAGES
    );
    assert!(e.iter().all(|x| x.1 == "done"), "{e:?}");
    // every stage says it began before it says it ended
    assert_eq!(lines[0], Line::new("runtime.fetch", "running", 0.0, ""));
    assert!(lines
        .iter()
        .any(|l| l.stage == "runtime.fetch" && l.progress == 0.5 && l.message == "half"));
    // a stage that reports twice a second says a thing once: the page and the log get a line when the words change
    assert_eq!(lines.iter().filter(|l| l.message == "half").count(), 1);
    assert!(lines
        .iter()
        .any(|l| l.stage == "setup" && l.message == "xnu.build: compiling"));
    assert!(
        lines.iter().all(|l| !l.message.contains("kkkk")),
        "the key is in no line"
    );
}

#[test]
fn a_machine_with_the_distribution_and_the_reservation_skips_three_stages() {
    let h = Scripted {
        distro: true,
        reserved: 8,
        free: 1 << 30, // an install that is there is not asked for room again
        ..Scripted::empty()
    };
    let (ok, lines) = go(&request(true), &h);
    assert!(ok);
    assert_eq!(h.calls(), ["store_key 64", "download", "setup kdk.dmg update.zip"]);
    let e = ends(&lines);
    assert_eq!(e.iter().filter(|x| x.1 == "skipped").count(), 3, "{e:?}");
}

#[test]
fn vhdx_creation_failure_fails_install_instead_of_silently_falling_back() {
    let h = Scripted {
        distro: true,
        reserved: 8,
        has_key: true,
        fail: Some(("ensure_system_disk", "unsupported file system exFAT")),
        ..Scripted::empty()
    };
    let (ok, lines) = go(&request(false), &h);
    assert!(!ok, "install must fail when VHDX creation fails");
    let last = lines.last().unwrap();
    assert_eq!((last.stage.as_str(), last.state.as_str()), ("setup", "failed"));
    assert!(last.message.contains("exFAT"), "{last:?}");
}

#[test]
fn a_drive_without_room_fails_before_anything_is_fetched() {
    let h = Scripted {
        free: 61 << 30,
        ..Scripted::empty()
    };
    let (ok, lines) = go(&request(true), &h);
    assert!(!ok);
    assert!(h.calls().is_empty());
    let last = lines.last().unwrap();
    assert_eq!((last.stage.as_str(), last.state.as_str()), ("runtime.fetch", "failed"));
    assert!(
        last.message.contains("61 GB") && last.message.contains("100 GB"),
        "{}",
        last.message
    );
}

#[test]
fn a_machine_without_wsl_is_told_what_to_run() {
    let h = Scripted {
        kernel: None,
        ..Scripted::empty()
    };
    let (ok, lines) = go(&request(true), &h);
    assert!(!ok);
    assert!(lines.last().unwrap().message.contains("wsl --install"));
    assert!(h.calls().is_empty());
}

#[test]
fn a_package_for_another_kernel_is_accepted_for_local_kernel_fallback() {
    let h = Scripted::empty();
    let name = "beringia-runtime-0.1.0-wsl6.6.87.2-microsoft-standard-WSL2.tar.zst";
    let req = Request {
        package: Some(PathBuf::from("/d").join(name)),
        ..request(true)
    };
    let (ok, lines) = go(&req, &h);
    assert!(ok);
    assert_eq!(h.calls()[0], format!("import {name}"));
    assert!(lines.iter().any(|l| l.stage == "runtime.fetch" && l.state == "skipped"));
}

#[test]
fn a_non_runtime_file_is_refused() {
    let h = Scripted::empty();
    let req = Request {
        package: Some(PathBuf::from("/d/not-a-beringia-package.tar.zst")),
        ..request(true)
    };
    let (ok, lines) = go(&req, &h);
    assert!(!ok);
    assert!(h.calls().is_empty());
    let m = &lines.last().unwrap().message;
    assert!(m.contains("not a Beringia runtime package"), "{m}");
}

#[test]
fn a_package_from_a_file_is_imported_without_a_fetch() {
    let h = Scripted::empty();
    let name = format!("beringia-runtime-0.1.0-wsl{K}.tar.zst");
    let req = Request {
        package: Some(PathBuf::from("/d").join(&name)),
        ..request(true)
    };
    let (ok, _) = go(&req, &h);
    assert!(ok);
    assert_eq!(h.calls()[0], format!("import {name}"));
}

#[test]
fn a_failed_download_stops_before_setup() {
    let h = Scripted {
        fail: Some(("download", "drive D: has 3 GB free; the downloads need 12 GB more")),
        ..Scripted::empty()
    };
    let (ok, lines) = go(&request(true), &h);
    assert!(!ok);
    assert_eq!(h.calls().last().unwrap(), "download");
    let last = lines.last().unwrap();
    assert_eq!((last.stage.as_str(), last.state.as_str()), ("downloads", "failed"));
    assert!(last.message.contains("3 GB free"));
}

#[test]
fn a_paused_download_is_paused_not_failed() {
    let h = Scripted {
        fail: Some(("download", PAUSED)),
        ..Scripted::empty()
    };
    let (ok, lines) = go(&request(true), &h);
    assert!(!ok);
    assert_eq!(lines.last().unwrap().state, "paused");
}

#[test]
fn a_setup_that_fails_is_the_install_s_failure() {
    let h = Scripted {
        fail: Some(("setup kdk.dmg update.zip", "sudo: a password is required")),
        ..Scripted::empty()
    };
    let (ok, lines) = go(&request(true), &h);
    assert!(!ok);
    let last = lines.last().unwrap();
    assert_eq!((last.stage.as_str(), last.state.as_str()), ("setup", "failed"));
    assert_eq!(last.message, "sudo: a password is required");
}

#[test]
fn a_retry_without_a_key_goes_on_when_the_key_is_there() {
    let h = Scripted {
        distro: true,
        reserved: 8,
        has_key: true,
        ..Scripted::empty()
    };
    let (ok, lines) = go(&request(false), &h);
    assert!(ok);
    assert_eq!(h.calls(), ["download", "setup kdk.dmg update.zip"]);
    assert!(ends(&lines).contains(&("key".to_string(), "skipped".to_string())));
}

#[test]
fn a_retry_without_a_key_fails_when_it_is_not() {
    let h = Scripted {
        distro: true,
        reserved: 8,
        ..Scripted::empty()
    };
    let (ok, lines) = go(&request(false), &h);
    assert!(!ok);
    assert!(
        h.calls().is_empty(),
        "nothing is downloaded for an install that cannot be set up"
    );
    assert_eq!(lines.last().unwrap().message, "the key is missing: paste it again");
}

#[test]
fn wsl_text_reads_both_encodings() {
    let utf16: Vec<u8> = "Beringia\r\nUbuntu-24.04\r\n"
        .encode_utf16()
        .flat_map(|u| u.to_le_bytes())
        .collect();
    assert_eq!(wsl_text(&utf16), "Beringia\r\nUbuntu-24.04\r\n");
    assert_eq!(
        wsl_text("内核版本: 6.18.58.1-1\n".as_bytes()),
        "内核版本: 6.18.58.1-1\n"
    );
    assert_eq!(wsl_text(b""), "");
}

// --- the same install without the window: beringia-ui.exe --install … (Task 6) ---

use beringia_app::install::{line_json, parse_args, Headless};

fn args(a: &[&str]) -> Result<Option<Headless>, String> {
    parse_args(a.iter().map(|s| s.to_string()))
}

#[test]
fn no_install_argument_is_the_window() {
    assert_eq!(args(&[]), Ok(None));
    assert_eq!(args(&["--at-sign-in"]), Ok(None));
}

#[test]
fn install_arguments() {
    let h = args(&[
        "--install",
        "--dir",
        "D:\\wsl\\Beringia 测试",
        "--key-file",
        "D:\\k.txt",
        "--package",
        "D:\\p.tar.zst",
        "--distro",
        "BeringiaFirstRun",
        "--log",
        "D:\\lines.jsonl",
    ])
    .unwrap()
    .unwrap();
    assert_eq!(
        h,
        Headless::Install {
            dir: "D:\\wsl\\Beringia 测试".into(),
            key_file: Some("D:\\k.txt".into()),
            package: Some("D:\\p.tar.zst".into()),
            distro: Some("BeringiaFirstRun".into()),
            log: Some("D:\\lines.jsonl".into()),
            reserve: false,
        }
    );
    // a retry needs no key
    assert!(matches!(
        args(&["--install", "--dir", "D:\\b"]),
        Ok(Some(Headless::Install { key_file: None, .. }))
    ));
}

#[test]
fn bad_install_arguments_say_what_is_wrong() {
    assert_eq!(args(&["--install"]).unwrap_err(), "--install needs --dir <folder>");
    assert_eq!(args(&["--install", "--dir"]).unwrap_err(), "--dir needs a value");
    assert_eq!(
        args(&["--install", "--dir", "x", "--frob"]).unwrap_err(),
        "unknown argument --frob"
    );
    assert_eq!(args(&["--uninstall"]).unwrap_err(), "--uninstall needs --distro <name>");
}

#[test]
fn uninstall_names_its_distribution() {
    assert_eq!(
        args(&["--uninstall", "--distro", "BeringiaFirstRun"]),
        Ok(Some(Headless::Uninstall {
            distro: "BeringiaFirstRun".into()
        }))
    );
}

#[test]
fn a_line_as_json() {
    let l = Line::new("downloads", "running", 0.5, "7.4 of 19.5 GB \"x\"");
    let v: serde_json::Value = serde_json::from_str(&line_json(&l)).unwrap();
    assert_eq!(v["stage"], "downloads");
    assert_eq!(v["state"], "running");
    assert_eq!(v["progress"], 0.5);
    assert_eq!(v["message"], "7.4 of 19.5 GB \"x\"");
    assert!(!line_json(&l).contains('\n'));
}

// --- what the review found (2026-12-18) ---

#[test]
fn memory_is_not_reserved_without_the_user_s_word() {
    // .wslconfig is changed and WSL restarted only when the request says the user agreed
    let h = Scripted::empty();
    let req = Request {
        reserve: false,
        ..request(true)
    };
    let (ok, lines) = go(&req, &h);
    assert!(!ok);
    let last = lines.last().unwrap();
    assert_eq!((last.stage.as_str(), last.state.as_str()), ("memory", "failed"));
    assert!(last.message.contains(".wslconfig"), "{}", last.message);
    assert!(!h.calls().iter().any(|c| c.starts_with("reserve")), "{:?}", h.calls());
    // reserved already: nothing to agree to
    let h = Scripted {
        reserved: 8,
        ..Scripted::empty()
    };
    assert!(go(&req, &h).0);
}

#[test]
fn a_path_is_quoted_for_the_shell_wsl_gives_the_line_to() {
    use beringia_app::install::sh_quote;
    assert_eq!(
        sh_quote("/mnt/d/Beringia/downloads/a.zip"),
        "'/mnt/d/Beringia/downloads/a.zip'"
    );
    assert_eq!(sh_quote("/mnt/c/Users/O'Brien/x"), r"'/mnt/c/Users/O'\''Brien/x'");
    assert_eq!(sh_quote("/mnt/d/R&D (x);$y `z`/张 三"), "'/mnt/d/R&D (x);$y `z`/张 三'");
}

#[test]
fn only_a_distribution_this_panel_imported_is_its_to_remove() {
    use beringia_app::install::{made_here, mark};
    let dir = std::env::temp_dir().join(format!("beringia-mark-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!made_here(&dir, "Beringia"), "no folder");
    std::fs::create_dir_all(dir.join("wsl")).unwrap();
    assert!(!made_here(&dir, "Beringia"), "no mark");
    mark(&dir, "Beringia").unwrap();
    assert!(made_here(&dir, "Beringia"));
    assert!(!made_here(&dir, "Ubuntu-24.04"), "another distribution");
    assert!(!made_here(std::path::Path::new(""), "Beringia"), "no folder known");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_key_file_with_a_byte_order_mark_is_a_key() {
    let k = format!("\u{feff}{}\r\n", "k".repeat(64));
    assert!(Key::parse(&k).is_ok());
}

#[test]
fn headless_install_reserves_memory_only_when_told() {
    let Ok(Some(Headless::Install { reserve, .. })) = args(&["--install", "--dir", "D:\\b"]) else {
        panic!()
    };
    assert!(!reserve);
    let Ok(Some(Headless::Install { reserve, .. })) = args(&["--install", "--dir", "D:\\b", "--reserve-memory"]) else {
        panic!()
    };
    assert!(reserve);
    assert!(args(&["--install", "--uninstall", "--distro", "X", "--dir", "D:\\b"]).is_err());
}
