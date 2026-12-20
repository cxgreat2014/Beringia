// SPDX-License-Identifier: GPL-2.0-or-later
//! Pure-Rust helpers for pixel format sizing, MSL argument quoting, pipeline error retry parsing,
//! surface keys, and display 2 size parsing. Unit-tested on Linux.

/// Bytes per pixel for `MTLPixelFormat` (matching `xcmPixelFormatBpp`).
pub fn pixel_format_bpp(fmt: u64) -> usize {
    match fmt {
        // A8Unorm(1), R8Unorm(10), R8Snorm(12), R8Uint(13), R8Sint(14), Stencil8(253)
        1 | 10 | 12 | 13 | 14 | 253 => 1,
        // R16*(20,22,23,24,25), RG8*(30,32,33,34), Depth16Unorm(250)
        20 | 22 | 23 | 24 | 25 | 30 | 32 | 33 | 34 | 250 => 2,
        // RGBA16*(110,112,113,114,115), RG32*(103,104,105), Depth32Float_Stencil8(260), BGRA10_XR(_sRGB)(552,553)
        110 | 112 | 113 | 114 | 115 | 103 | 104 | 105 | 260 | 552 | 553 => 8,
        // RGBA32*(123,124,125)
        123..=125 => 16,
        _ => 4,
    }
}

/// Shell-quote an argument for `MTLCompiler`'s command-line string (matching `xcmQuoteArg`).
pub fn quote_arg(text: &str) -> String {
    if !text.contains([' ', '\t', '"', '\\', '\'']) {
        return text.to_string();
    }
    let escaped = text.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

/// Parse `InvalidDescriptor(VertexAttribute { attribute: N` from an `xm2v_last_error()` string.
pub fn parse_missing_vattr_error(err: &str) -> Option<u32> {
    let prefix = "InvalidDescriptor(VertexAttribute { attribute: ";
    let rest = err.split_once(prefix)?.1;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    let idx: u32 = digits.parse().ok()?;
    (idx < 31).then_some(idx)
}

/// Parse `InvalidDescriptor(ColorAttachment { index: N` from an `xm2v_last_error()` string.
pub fn parse_missing_color_error(err: &str) -> Option<u32> {
    let prefix = "InvalidDescriptor(ColorAttachment { index: ";
    let rest = err.split_once(prefix)?.1;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    let idx: u32 = digits.parse().ok()?;
    (idx < 8).then_some(idx)
}

/// Key combining IOSurface ID and plane index (matching `xcmSurfaceRootKey`).
#[inline]
pub fn surface_root_key(surface_id: u32, plane: usize) -> u64 {
    ((surface_id as u64) << 8) | ((plane as u64) & 0xff)
}

/// Parse `"W H ..."` from `/var/tmp/beringia-displays`.
pub fn parse_display2_size(text: &str) -> Option<(u32, u32)> {
    let mut it = text.split_whitespace();
    let w: u32 = it.next()?.parse().ok()?;
    let h: u32 = it.next()?.parse().ok()?;
    if w > 0 && h > 0 {
        Some((w, h))
    } else {
        None
    }
}

/// Build the `MTLCompiler` request payload for `newLibraryWithSource` (type 13).
pub fn build_source_codegen_request(source: &[u8], args: &str) -> Vec<u8> {
    let source_bytes = (source.len() + 1 + 3) & !3usize;
    let option_bytes = args.len() + 1;
    let mut req = vec![0u8; 16 + source_bytes + option_bytes];
    req[0..8].copy_from_slice(&(source_bytes as u64).to_le_bytes());
    req[8..16].copy_from_slice(&(option_bytes as u64).to_le_bytes());
    req[16..16 + source.len()].copy_from_slice(source);
    req[16 + source_bytes..16 + source_bytes + args.len()].copy_from_slice(args.as_bytes());
    req
}

/// Build the `MTLCompiler` request payload for `newLibraryWithStitchedDescriptor` (type 14).
pub fn build_stitched_codegen_request(dag: &str, bitcodes: &[&[u8]]) -> Vec<u8> {
    let mut req = Vec::new();
    let push_u32 = |v: &mut Vec<u8>, x: u32| v.extend_from_slice(&x.to_le_bytes());
    push_u32(&mut req, 0x6461_6720); // 'dag '
    req.extend_from_slice(dag.as_bytes());
    req.push(0);
    push_u32(&mut req, 0x6e75_6d66); // 'numf'
    push_u32(&mut req, bitcodes.len() as u32);
    for bc in bitcodes {
        push_u32(&mut req, 0x6269_7463); // 'bitc'
        push_u32(&mut req, bc.len() as u32);
        req.extend_from_slice(bc);
    }
    // macOS 27 MTLCompilerObject::stitchFunctionDag trailing slots
    push_u32(&mut req, 0x6e75_6d73);
    push_u32(&mut req, 0); // 'nums'
    push_u32(&mut req, 0x7074_666d);
    push_u32(&mut req, 0); // 'ptfm'
    push_u32(&mut req, 0x6172_6964);
    push_u32(&mut req, 0); // 'arid'
    req
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bpp_and_quoting_and_parsers() {
        assert_eq!(pixel_format_bpp(1), 1);
        assert_eq!(pixel_format_bpp(25), 2);
        assert_eq!(pixel_format_bpp(80), 4);
        assert_eq!(pixel_format_bpp(115), 8);
        assert_eq!(pixel_format_bpp(552), 8);
        assert_eq!(pixel_format_bpp(125), 16);

        assert_eq!(quote_arg("-DFOO=1"), "-DFOO=1");
        assert_eq!(quote_arg("-DFOO=a b"), "\"-DFOO=a b\"");
        assert_eq!(quote_arg(r#"-DFOO="x""#), r#""-DFOO=\"x\"""#);

        assert_eq!(
            parse_missing_vattr_error("err: InvalidDescriptor(VertexAttribute { attribute: 4 })"),
            Some(4)
        );
        assert_eq!(
            parse_missing_vattr_error("InvalidDescriptor(VertexAttribute { attribute: 31 })"),
            None
        );
        assert_eq!(
            parse_missing_color_error("InvalidDescriptor(ColorAttachment { index: 3 })"),
            Some(3)
        );
        assert_eq!(
            parse_missing_color_error("InvalidDescriptor(ColorAttachment { index: 8 })"),
            None
        );

        assert_eq!(surface_root_key(0x1234, 1), 0x123401);
        assert_eq!(parse_display2_size("1920 1080 2\n"), Some((1920, 1080)));
        assert_eq!(parse_display2_size("0 1080"), None);
    }

    #[test]
    fn codegen_requests_match_wire_layout() {
        let req = build_source_codegen_request(b"kernel void f(){}", "-std=metal3.1");
        let src_bytes = u64::from_le_bytes(req[0..8].try_into().unwrap());
        let opt_bytes = u64::from_le_bytes(req[8..16].try_into().unwrap());
        assert_eq!(src_bytes, 20);
        assert_eq!(opt_bytes, 14);
        assert_eq!(req.len(), 16 + 20 + 14);

        let stitched = build_stitched_codegen_request("dagtext", &[b"abc"]);
        assert_eq!(&stitched[0..4], &0x6461_6720u32.to_le_bytes());
        assert!(stitched.len() > 32);
    }
}
