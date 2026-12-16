// SPDX-License-Identifier: GPL-2.0-only
//! The MIG server check on synthetic headers; the expected messages are what XNU's script printed for the same files.
use super::*;

fn files(names: &[&str]) -> Vec<String> {
    names.iter().map(|s| s.to_string()).collect()
}

const A: &str = "struct {\n\tsize_t,vm_size_t:vm_address_t;\n\tvm_address_t\treserved;\t/* Reserved */ size_t\n  \
                 (size_t) *size_t vm_size_ut x\r\n\u{b}caddr_t\u{c}\n";

fn read(p: &str) -> Result<String, String> {
    match p {
        "a_server.h" => Ok(A.into()),
        "b.c.h" => Ok("pointer_t\n".into()),
        "clean_server.h" => Ok(String::new()),
        _ => Err(format!("{p}: No such file or directory")),
    }
}

#[test]
fn a_type_counts_only_as_a_word_of_its_own() {
    for line in [
        "size_t",
        " size_t ",
        "x,size_t;",
        "a:size_t",
        "\u{b}size_t\u{1f}",
        "\u{a0}size_t\u{2003}",
    ] {
        assert!(names(line, "size_t"), "{line:?}");
    }
    for line in [
        "(size_t)",
        "*size_t",
        "size_t*",
        "vm_size_t",
        "size_ut",
        "size_t[2]",
        "xsize_t",
    ] {
        assert!(!names(line, "size_t"), "{line:?}");
    }
    // a later occurrence counts when an earlier one is part of a longer word
    assert!(names("vm_size_t size_t", "size_t"));
}

#[test]
fn each_type_named_on_a_line_is_an_error_in_the_list_s_order() {
    let (lines, code) = check(
        "PROG",
        &files(&["clock_server.c", "clean_server.c", "a_server.c", "b.c.c"]),
        &read,
    );
    assert_eq!(code, 1);
    let l = "Line is \"size_t,vm_size_t:vm_address_t;\"";
    assert_eq!(
        lines[..5],
        [
            format!("error: Found safe type \"vm_address_t\" in a_server.h:2. {l}"),
            format!("error: Found safe type \"vm_size_t\" in a_server.h:2. {l}"),
            format!("error: Found safe type \"size_t\" in a_server.h:2. {l}"),
            "error: Found safe type \"caddr_t\" in a_server.h:5. Line is \"caddr_t\"".to_string(),
            "error: Found safe type \"pointer_t\" in b.c.h:1. Line is \"pointer_t\"".to_string(),
        ]
    );
    assert_eq!(lines.len(), 6);
    assert!(lines[5].starts_with("error: PROG: Safe types were used in MIG in violation of VM API sanitization"));
    assert_eq!(lines[5].lines().count(), 3);
    assert!(lines[5].lines().skip(1).all(|l| l.starts_with("\t- ")));
}

#[test]
fn exempt_servers_are_not_read_and_clean_ones_pass() {
    let all: Vec<String> = EXEMPT
        .iter()
        .map(|s| s.to_string())
        .chain(["clean_server.c".into()])
        .collect();
    assert_eq!(check("PROG", &all, &read), (vec![], 0));
    // only the name as the rule passes it is exempt
    assert_eq!(check("PROG", &files(&["./clock_server.c"]), &read).1, 1);
    assert_eq!(check("PROG", &files(&["clean_server.h"]), &read), (vec![], 0));
}

#[test]
fn arguments_that_end_the_check() {
    assert_eq!(
        check("PROG", &[], &read),
        (
            vec!["error: usage: python vm_api_enforcement.py filename [extra_filename...]".to_string()],
            1
        )
    );
    // what came before is still reported, then nothing more
    assert_eq!(
        check("PROG", &files(&["b.c.c", "x.txt", "a_server.c"]), &read),
        (
            vec![
                "error: Found safe type \"pointer_t\" in b.c.h:1. Line is \"pointer_t\"".to_string(),
                "error: File should be a .c or .h file: x.txt".to_string(),
            ],
            1
        )
    );
    let (lines, code) = check("PROG", &files(&["missing.c"]), &read);
    assert_eq!((lines.len(), code), (1, 1));
}
