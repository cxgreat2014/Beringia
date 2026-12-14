// SPDX-License-Identifier: GPL-2.0-only
//! What the installer fetches for the macOS Beringia supports (G0.4: 26.5.1, 25F80; the newest with both an Intel full
//! update package and XNU's source). Until Beringia's releases carry a manifest of their own (G5's Beringia updates),
//! the values are these, each with its evidence: r0's g0/findings.md "Intel full update packages" (URL, size; Apple's
//! file is named by its SHA-1, as Apple's MobileAsset catalogs give it) and "KDK 26.5.1 (25F80)" (the mirror's
//! release, size and SHA-256; the package inside carries Apple's signature, checked before use).
use crate::download::Item;

pub const MACOS_VERSION: &str = "26.5.1";
pub const MACOS_BUILD: &str = "25F80";

/// Apple's full update package for 25F80 (Intel).
pub fn macos_update() -> Item {
    Item {
        name: format!("macOS {MACOS_VERSION} ({MACOS_BUILD})"),
        url: "https://updates.cdn-apple.com/2026SpringFCS/patches/122-88867/DF30B6AF-0174-412F-97FE-5104DD0DDCF6/\
              com_apple_MobileAsset_MacSoftwareUpdate/fd6a595cddbdcb3ba82376aec0776b202b0ee0ef.zip"
            .into(),
        size: 18_272_810_057,
        digest: "sha1:fd6a595cddbdcb3ba82376aec0776b202b0ee0ef".into(),
        file: "macOS-26.5.1-25F80.zip".into(),
        // the CDN answers the MobileAsset client (g0/findings.md: HEAD with UA MobileAsset/1.0)
        agent: "MobileAsset/1.0".into(),
    }
}

/// The Kernel Debug Kit for 25F80, from the public mirror of Apple's (dortania/KdkSupportPkg).
pub fn kdk() -> Item {
    Item {
        name: format!("Kernel Debug Kit {MACOS_VERSION} ({MACOS_BUILD})"),
        url:
            "https://github.com/dortania/KdkSupportPkg/releases/download/25F80/Kernel_Debug_Kit_26.5.1_build_25F80.dmg"
                .into(),
        size: 1_179_405_545,
        digest: "sha256:c4e62467fff1a372e85a897869bc3144d5f14bba94d3a7fdde2e5508df8475d7".into(),
        file: "Kernel_Debug_Kit_26.5.1_build_25F80.dmg".into(),
        agent: String::new(),
    }
}

/// Where downloads go: %LOCALAPPDATA%\Beringia\downloads (BERINGIA_DOWNLOADS names another).
pub fn download_dir() -> Option<std::path::PathBuf> {
    if let Some(d) = std::env::var_os("BERINGIA_DOWNLOADS") {
        return Some(d.into());
    }
    std::env::var_os("LOCALAPPDATA").map(|d| std::path::PathBuf::from(d).join("Beringia").join("downloads"))
}
