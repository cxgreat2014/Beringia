// SPDX-License-Identifier: GPL-2.0-only
//! The script 更新 runs as root in the Beringia distribution to put a runtime package in place of /opt/beringia
//! (selfupdate::runtime_script), for a manual update or a test:
//!
//!     cargo run -q -p beringia-app --example runtime-script -- PACKAGE_AS_WSL_SEES_IT > s.sh
//!     wsl.exe -d Beringia -u root -- sh -c "$(cat s.sh)"
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [pkg] = args.as_slice() else {
        eprintln!("usage: runtime-script PACKAGE");
        std::process::exit(2);
    };
    print!(
        "{}",
        beringia_app::selfupdate::runtime_script(pkg, "", "/sys/class/beringia")
    );
}
