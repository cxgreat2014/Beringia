// SPDX-License-Identifier: GPL-2.0-only
//! XNU's check that its MIG servers take VM types unsafe (`osfmk/mach/Makefile`'s `checked` rule, which ran
//! `$(PYTHON) tools/vm_sanitize_enforcement.py X_server.c ...`): `beringia xnu vm-sanitize-check X_server.c ...`,
//! which the make configuration of `beringia toolchain setup` puts in that rule's place. Written from what XNU's
//! script (xnu-12377.121.6) does, as a black box: its messages and exit status compared on the kernel's 20 MIG servers
//! and on synthetic files that pass and fail; its code was not read.
//!
//! Each argument in turn: one not ending in `.c` or `.h` ends the check at once (status 1); one of the servers in
//! [`EXEMPT`], named exactly so, is skipped; any other is read as its header (`.c` made `.h`). A line of the header
//! that names one of the [`SAFE`] types (delimited by the line's ends, white space, `,`, `:` or `;`) is an error, one
//! for each type it names, except the `reserved` field of MIG's own reply structure. After the last file, if there
//! were errors, the explanation of the rule follows (with this command's path where the script printed its own) and
//! the status is 1.
use std::fs;
use std::process::ExitCode;

use super::availability::{py_lines, py_space};

/// The servers that are not about VM, by the name the rule passes.
pub const EXEMPT: [&str; 15] = [
    "arcade_register_server.c",
    "clock_server.c",
    "exc_server.c",
    "mach_eventlink_server.c",
    "mach_exc_server.c",
    "mach_notify_server.c",
    "mach_port_server.c",
    "mach_voucher_server.c",
    "memory_entry_server.c",
    "processor_server.c",
    "processor_set_server.c",
    "restartable_server.c",
    "task_server.c",
    "thread_act_server.c",
    "upl_server.c",
];

/// The safe types a server must not take, in the order their errors are reported for a line.
pub const SAFE: [&str; 25] = [
    "mach_vm_address_t",
    "mach_vm_offset_t",
    "mach_vm_size_t",
    "vm_address_t",
    "vm_offset_t",
    "vm_size_t",
    "vm_map_address_t",
    "vm_map_offset_t",
    "vm_map_size_t",
    "memory_object_offset_t",
    "memory_object_size_t",
    "vm_object_offset_t",
    "vm_object_size_t",
    "pointer_t",
    "vm32_address_t",
    "vm32_offset_t",
    "vm32_size_t",
    "vm_prot_t",
    "vm_inherit_t",
    "vm_behavior_t",
    "caddr_t",
    "user_addr_t",
    "size_t",
    "user_size_t",
    "mach_vm_range_recipe_v1_t",
];

/// MIG's reply structures carry this field; it is not an input.
const RESERVED: &str = "vm_address_t\treserved;\t/* Reserved */";

fn delimiter(c: char) -> bool {
    py_space(c) || matches!(c, ',' | ':' | ';')
}

/// Whether `ty` stands in `line` as a word of its own.
pub fn names(line: &str, ty: &str) -> bool {
    line.match_indices(ty).any(|(i, _)| {
        let before = line[..i].chars().next_back();
        let after = line[i + ty.len()..].chars().next();
        before.is_none_or(delimiter) && after.is_none_or(delimiter)
    })
}

/// The errors of a header's text (`path` as reported).
pub fn check_text(path: &str, text: &str) -> Vec<String> {
    let mut errors = Vec::new();
    for (n, line) in py_lines(text).iter().enumerate() {
        let line = line.strip_suffix('\n').unwrap_or(line);
        if line.contains(RESERVED) {
            continue;
        }
        for ty in SAFE {
            if names(line, ty) {
                errors.push(format!(
                    "error: Found safe type \"{ty}\" in {path}:{}. Line is \"{}\"",
                    n + 1,
                    line.trim_matches(py_space)
                ));
            }
        }
    }
    errors
}

/// The check: messages on stderr, the exit status.
pub fn main(prog: &str, files: &[String]) -> ExitCode {
    let (lines, code) = check(prog, files, &|p| {
        let b = fs::read(p).map_err(|e| format!("{p}: {e}"))?;
        String::from_utf8(b).map_err(|e| format!("{p}: {e}"))
    });
    for l in lines {
        eprintln!("{l}");
    }
    ExitCode::from(code)
}

/// The messages and exit status for these arguments, headers read by `read`.
pub fn check(prog: &str, files: &[String], read: &dyn Fn(&str) -> Result<String, String>) -> (Vec<String>, u8) {
    if files.is_empty() {
        return (
            vec!["error: usage: python vm_api_enforcement.py filename [extra_filename...]".into()],
            1,
        );
    }
    let mut out = Vec::new();
    let mut found = false;
    for f in files {
        if !f.ends_with(".c") && !f.ends_with(".h") {
            out.push(format!("error: File should be a .c or .h file: {f}"));
            return (out, 1);
        }
        if EXEMPT.contains(&f.as_str()) {
            continue;
        }
        let header = match f.strip_suffix(".c") {
            Some(stem) => format!("{stem}.h"),
            None => f.clone(),
        };
        let text = match read(&header) {
            Ok(t) => t,
            Err(e) => {
                out.push(format!("error: {e}"));
                return (out, 1);
            }
        };
        let errors = check_text(&header, &text);
        found |= !errors.is_empty();
        out.extend(errors);
    }
    if found {
        out.push(format!(
            "error: {prog}: Safe types were used in MIG in violation of VM API sanitization enforcement.\n\
             \t- If you created a new MIG file that is not related to Virtual Memory, you will want to add it to the \
             list of exceptions in this Python script.\n\
             \t- If your work is related to Virtual Memory, you need to use unsafe types for userspace inputs. Make \
             sure you define VM_KERNEL_SERVER in the MIG file, and that the safe type is associated to an unsafe type \
             via VM_UNSAFE_TYPE/VM_TYPE_SAFE_UNSAFE. Learn more by reading doc/vm/sanitize.md."
        ));
        return (out, 1);
    }
    (out, 0)
}

#[cfg(test)]
mod tests;
