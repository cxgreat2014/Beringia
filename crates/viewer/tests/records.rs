// SPDX-License-Identifier: GPL-2.0-only
//! The records each event writes, against tools/input/viewer.py's own: tests/fixtures/viewer_py.tsv is what its Input
//! class wrote for every keysym its tables know (and others it dropped), each button and wheel button, moves on
//! several frame sizes and everything let go, called headless before the script was removed. The one ruled
//! difference: what is let go at once goes lowest usage first, where the script went in its set's order.
use std::io::Write;
use std::sync::{Arc, Mutex};

use beringia_viewer::input::Input;

#[derive(Clone, Default)]
struct Tape(Arc<Mutex<Vec<u8>>>);

impl Write for Tape {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn hex(b: &[u8]) -> Vec<String> {
    b.chunks(32)
        .map(|r| r.iter().map(|x| format!("{x:02x}")).collect())
        .collect()
}

#[test]
fn every_event_writes_the_scripts_records() {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/viewer_py.tsv")).unwrap();
    let mut cases = 0;
    let mut keysyms = 0;
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let fields: Vec<&str> = line.split('\t').collect();
        let eq = fields.iter().position(|f| *f == "=").expect("=");
        let (ops, want) = (&fields[1..eq], &fields[eq + 1..]);
        assert_eq!(ops.len(), want.len(), "{line}");
        let (w, h) = fields[0].split_once(' ').unwrap();
        let tape = Tape::default();
        let mut input = Input::new(w.parse().unwrap(), h.parse().unwrap(), Some(Box::new(tape.clone())));
        for (op, want) in ops.iter().zip(want) {
            let before = tape.0.lock().unwrap().len();
            let (kind, arg) = op.split_once(' ').unwrap_or((op, ""));
            match kind {
                "k1" | "k0" => {
                    input.key(arg, kind == "k1").unwrap();
                    keysyms += 1;
                }
                "b1" | "b0" => input.button(arg.parse().unwrap(), kind == "b1").unwrap(),
                "m" => {
                    let (x, y) = arg.split_once(' ').unwrap();
                    input.move_to(x.parse().unwrap(), y.parse().unwrap()).unwrap();
                }
                "r" => input.release_all().unwrap(),
                _ => panic!("{op}"),
            }
            let mut got = hex(&tape.0.lock().unwrap()[before..]);
            let mut want: Vec<String> = if *want == "-" {
                Vec::new()
            } else {
                want.split(' ').map(str::to_string).collect()
            };
            if kind == "r" {
                got.sort();
                want.sort();
            }
            assert_eq!(got, want, "{op:?} in {line:?}");
        }
        cases += 1;
    }
    assert!(cases > 300 && keysyms > 1000, "{cases} cases, {keysyms} key events");
}

#[test]
fn what_is_let_go_at_once_goes_lowest_usage_first() {
    let tape = Tape::default();
    let mut input = Input::new(10, 10, Some(Box::new(tape.clone())));
    for k in ["Control_L", "Alt_L", "Delete"] {
        input.key(k, true).unwrap();
    }
    input.button(1, true).unwrap();
    let before = tape.0.lock().unwrap().len();
    input.release_all().unwrap();
    let got: Vec<(u32, u32)> = tape.0.lock().unwrap()[before..]
        .chunks(32)
        .map(|r| {
            (
                u32::from_le_bytes(r[0..4].try_into().unwrap()),
                u32::from_le_bytes(r[4..8].try_into().unwrap()),
            )
        })
        .collect();
    assert_eq!(got, [(1, 0x4c), (1, 0xe0), (1, 0xe2), (2, 0)]);
}

#[test]
fn frames_decode_as_the_script_converted_them() {
    use beringia_viewer::frames::{decode, Geometry, GrabError};
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/viewer_py_frames.tsv"
    ))
    .unwrap();
    let mut n = 0;
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let (geo, want) = line.split_once('\t').unwrap();
        let v: Vec<usize> = geo.split(' ').map(|s| s.parse().unwrap()).collect();
        let g = Geometry {
            width: v[0],
            height: v[1],
            stride: v[2],
        };
        let raw: Vec<u8> = (0..g.stride * g.height).map(|i| ((i * 31 + 7) % 256) as u8).collect();
        let mut rgb = vec![0u8; g.width * g.height * 3];
        let got = match decode(&raw, g, &mut rgb) {
            Ok(()) if rgb.is_empty() => "-".to_string(),
            Ok(()) => rgb.iter().map(|b| format!("{b:02x}")).collect(),
            Err(GrabError::Size(m)) => format!("error {m}"),
            Err(e) => panic!("{e:?}"),
        };
        assert_eq!(got, want, "{geo}");
        n += 1;
    }
    assert_eq!(n, 16);
}
