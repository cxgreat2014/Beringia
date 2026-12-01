// SPDX-License-Identifier: GPL-2.0-or-later
//! mkmetallib OUT NAME:STAGE:FILE.bc ...  (STAGE: vertex, fragment or kernel; metallib TYPE 0, 1, 2)
use metal2vulkan_devtools::metallib::{metallib, wrap, MtlbFunction};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    assert!(args.len() >= 2, "usage: mkmetallib OUT NAME:STAGE:FILE.bc ...");
    let parts: Vec<Vec<String>> = args[1..].iter().map(|a| a.splitn(3, ':').map(String::from).collect()).collect();
    let functions: Vec<MtlbFunction<'_>> = parts
        .iter()
        .map(|p| {
            assert_eq!(p.len(), 3, "NAME:STAGE:FILE.bc");
            let type_code = match p[1].as_str() {
                "vertex" => 0,
                "fragment" => 1,
                "kernel" => 2,
                s => panic!("unknown stage {s}"),
            };
            let bitcode = wrap(&std::fs::read(&p[2]).expect("read bitcode"));
            MtlbFunction { name: &p[0], type_code, bitcode, constants: vec![], public: vec![], tags: vec![] }
        })
        .collect();
    std::fs::write(&args[0], metallib(&functions)).expect("write metallib");
}
