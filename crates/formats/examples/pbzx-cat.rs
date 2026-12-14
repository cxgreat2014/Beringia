// SPDX-License-Identifier: GPL-2.0-only
//! A pbzx stream (an update's payload.NNN, a package's Payload) decoded to standard output, its chunks on
//! BERINGIA_PBZX_THREADS threads (default: the CPUs, at most 16): `cargo run --release --example pbzx-cat -- FILE`.
use std::io::{self, BufReader};

use beringia_formats::pbzx::Reader;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args().nth(1).ok_or("usage: pbzx-cat FILE")?;
    let f = BufReader::with_capacity(1 << 20, std::fs::File::open(&path)?);
    let n = io::copy(&mut Reader::new(f)?, &mut io::BufWriter::new(io::stdout().lock()))?;
    eprintln!("{n} bytes");
    Ok(())
}
