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
    let n = "beringia-runtime-0.1.0-wsl6.18.58.1-microsoft-standard-WSL2.tar.zst";
    assert_eq!(package_kernel(n).as_deref(), Some("6.18.58.1-microsoft-standard-WSL2"));
    assert_eq!(package_kernel("ubuntu.tar.gz"), None);
}

#[test]
fn enough_says_what_is_missing() {
    assert_eq!(enough(NEED_FREE), Ok(()));
    assert_eq!(enough(NEED_FREE - 5), Err(5));
}
