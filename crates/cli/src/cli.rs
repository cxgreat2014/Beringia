// SPDX-License-Identifier: GPL-2.0-only
//! The `beringia` command in WSL (and macOS's image tools there): main.rs runs `main` here on Unix.
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use beringia_image::manifest;
use clap::{Parser, Subcommand};

use crate::{chan, debug, desktop, host_check, install, panel, run, settings};

#[derive(Parser)]
#[command(
    name = "beringia",
    version = concat!(env!("CARGO_PKG_VERSION"), " (", env!("BERINGIA_COMMIT"), ")"),
    about = "macOS on WSL2: build its system image, run it, manage it",
    arg_required_else_help = true
)]
struct Cli {
    /// The hosted instance (default: BERINGIA_INSTANCE, else 0)
    #[arg(short = 'i', long, global = true)]
    instance: Option<u32>,
    /// The console channel (default: the instance's `/dev/beringia/<N>/chan`), or unix:PATH
    #[arg(long, global = true)]
    chan: Option<String>,
    /// Seconds to wait for macOS's end of the channel to answer
    #[arg(long, global = true, default_value_t = 10.0)]
    wait: f64,
    /// Seconds the channel's multiplexer stays without a client
    #[arg(long, global = true, default_value_t = 30.0, hide = true)]
    idle: f64,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// The configuration a run sees (scripts/lib/env.sh evaluates `beringia env --shell`)
    Env {
        /// As shell lines: `export NAME='value'` for the exported ones
        #[arg(long)]
        shell: bool,
    },
    /// Run a command in macOS over the console channel (no shell: `exec sh -c '...'` for one); exits with its status
    #[cfg(unix)]
    Exec {
        /// As USER (default: beringia, else root)
        #[arg(short = 'u', long)]
        user: Option<String>,
        /// In this directory (default: the user's home)
        #[arg(short = 'C', long)]
        cwd: Option<String>,
        /// NAME=VALUE for its environment
        #[arg(short = 'e', long = "env")]
        env: Vec<String>,
        /// On a pseudo-terminal
        #[arg(short = 't', long)]
        tty: bool,
        /// No stdin
        #[arg(short = 'n', long = "no-stdin")]
        no_stdin: bool,
        /// CMD [ARG...]
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        command: Vec<String>,
    },
    /// An interactive login shell in macOS over the console channel
    #[cfg(unix)]
    Console {
        /// As USER (default: beringia, else root)
        #[arg(short = 'u', long)]
        user: Option<String>,
        /// In this directory (default: the user's home)
        #[arg(short = 'C', long)]
        cwd: Option<String>,
    },
    /// What answers on macOS's end of the console channel
    #[cfg(unix)]
    Ping,
    /// Hold the console channel and multiplex it (started on demand)
    #[cfg(unix)]
    Mux {
        #[arg(long, hide = true)]
        ready_fd: Option<i32>,
    },
    /// Build, ensure the resident host modules are loaded, and boot hosted XNU instance N via `/dev/beringia-ctl`, as root
    #[cfg(unix)]
    Boot {
        /// Seconds to watch the kernel log before returning
        #[arg(default_value_t = 10)]
        seconds: u64,
        /// Hosted CPUs for this instance (default: BERINGIA_RUN_NCPUS)
        #[arg(long)]
        cpus: Option<u32>,
        /// First Linux CPU for this instance (default: auto from host CPU pool)
        #[arg(long)]
        linux_cpu: Option<u32>,
        /// Total RAM for this instance (e.g. 4G, 2048M; default: pool share)
        #[arg(long)]
        ram: Option<String>,
        /// Low (<4 GiB) RAM for this instance (e.g. 256M; default: 256M)
        #[arg(long)]
        low_ram: Option<String>,
    },
    /// List active hosted instances and host CPU/RAM pool status (`/dev/beringia-ctl`)
    #[cfg(unix)]
    Ps {
        #[arg(long)]
        json: bool,
    },
    /// Manage the resident `beringia_host` and `beringia_xnu` kernel modules, as root
    #[cfg(unix)]
    Host {
        #[command(subcommand)]
        command: HostCommand,
    },
    /// The Linux end of macOS's network link (beringiaN), as root: its address, DHCP and DNS (dnsmasq), IPv4
    /// forwarding and NAT
    #[cfg(unix)]
    Net {
        #[command(subcommand)]
        what: NetCommand,
    },
    /// End the desktop (through sudo for a user); with --run, shut down and destroy instance N via `/dev/beringia-ctl`,
    /// as root (add --unload to also unload the resident host modules when no other instances remain)
    #[cfg(unix)]
    Stop {
        /// The run itself, not the desktop entry around it
        #[arg(long)]
        run: bool,
        /// Unload `beringia_xnu` and `beringia_host` if no other instances remain active (with --run)
        #[arg(long)]
        unload: bool,
        #[arg(long)]
        json: bool,
    },
    /// Boot the desktop and report its phases as they are reached (through sudo for a user)
    #[cfg(unix)]
    Start {
        /// JSON lines, one per phase
        #[arg(long)]
        json: bool,
    },
    /// List available Vulkan/D3D12 GPUs on the WSL2 host (`beringia gpus [--json]`, v0.4.0)
    #[cfg(unix)]
    Gpus {
        #[arg(long)]
        json: bool,
    },
    /// Export a redacted diagnostic bundle (.zip) for issue triage (`beringia diagnostics export [OUT]`, v0.4.0)
    #[cfg(unix)]
    Diagnostics {
        #[command(subcommand)]
        command: DiagnosticsCommand,
    },
    /// Discover macOS `.app` bundles and convert app icons to Windows `.ico` (`beringia apps ...`, v0.5.0)
    #[cfg(unix)]
    Apps {
        #[command(subcommand)]
        command: AppsCommand,
    },
    /// Launch a macOS application by name, `.app` path, or bundle ID (`beringia launch Safari`, v0.5.0)
    #[cfg(unix)]
    Launch {
        /// App name (e.g. `Safari`), bundle ID (`com.apple.Safari`), or `/Applications/Foo.app`
        target: String,
    },
    /// Zero-copy install a `.dmg`, `.pkg`, or `.app` into macOS via BeringiaFS (`beringia install-app C:\...\App.dmg`, v0.5.0)
    #[cfg(unix)]
    InstallApp {
        /// Windows path (`C:\...`), WSL path (`/mnt/c/...`), or macOS path
        path: String,
    },
    /// Warm-suspend hosted macOS instance N (pauses hosted CPUs to ~0% host CPU while keeping RAM hot for ~2 s resume, v0.6.0)
    #[cfg(unix)]
    Suspend {
        #[arg(long)]
        json: bool,
    },
    /// Resume a warm-suspended macOS instance N in <2 s (v0.6.0)
    #[cfg(unix)]
    Resume {
        #[arg(long)]
        json: bool,
    },
    /// Run a command inside macOS, optionally detached in the background (`beringia run --detach -- <CMD...>`, v0.6.0)
    #[cfg(unix)]
    Run {
        /// Run in the background and return a job ID immediately
        #[arg(short = 'd', long)]
        detach: bool,
        #[arg(long)]
        json: bool,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, required = true)]
        command: Vec<String>,
    },
    /// Manage detached macOS background jobs (`beringia jobs list|logs|kill`, v0.6.0)
    #[cfg(unix)]
    Jobs {
        #[command(subcommand)]
        command: JobsCommand,
    },
    /// Pass Windows USB devices (including iPhone/iPad for Xcode) into WSL2/macOS via `usbipd-win` (`beringia usb ...`, v0.6.0)
    #[cfg(unix)]
    Usb {
        #[command(subcommand)]
        command: UsbCommand,
    },
    /// The instance's state and run
    #[cfg(unix)]
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Boot the hosted macOS to its desktop and show it, until its window is closed (as root)
    #[cfg(unix)]
    Desktop {
        /// End the desktop run of this instance, the same orderly way
        #[arg(long)]
        stop: bool,
        /// Print the desktop window's mode options for this configuration, one a line (the control panel's)
        #[arg(long, hide = true, conflicts_with = "stop")]
        window_args: bool,
    },
    /// Say when a booting instance reaches each phase (as the tree's owner; `beringia desktop` runs it)
    #[cfg(unix)]
    #[command(hide = true)]
    Phases {
        #[arg(long, default_value_t = 600.0)]
        timeout: f64,
        /// No time limit once WindowServer runs: a person is at macOS's setup or its login window (what the desktop
        /// entry asks for where the user sets macOS up)
        #[arg(long)]
        wait_for_setup: bool,
        /// The limit counts from the modules' load: before it the system disk is being made (the first start of an
        /// install whose user sets macOS up)
        #[arg(long)]
        limit_from_modules: bool,
        /// Print what macOS is asked to run, and end
        #[arg(long)]
        print_guest: bool,
    },
    /// The display side of a run: the window, gpud, the relay, the sound
    #[cfg(unix)]
    #[command(arg_required_else_help = true)]
    Display {
        #[command(subcommand)]
        command: DisplayCommand,
    },
    /// macOS's processor and memory, a JSON line a second
    #[cfg(unix)]
    Stats {
        /// JSON lines (the only output)
        #[arg(long)]
        json: bool,
    },
    /// A run's console lines as JSON
    #[cfg(unix)]
    #[command(group(clap::ArgGroup::new("which").required(true)))]
    Logs {
        /// The newest run's last lines
        #[arg(long, group = "which")]
        last: bool,
        /// That run's last lines, then each new one
        #[arg(long, value_name = "RUN_ID", group = "which")]
        follow: Option<String>,
        /// How many of the last lines
        #[arg(short = 'n', default_value_t = 20)]
        n: usize,
        /// JSON lines (the only output)
        #[arg(long)]
        json: bool,
    },
    /// Check the machine and the materials before a run (exit 1 when a check fails)
    #[cfg(unix)]
    Doctor {
        #[arg(long)]
        json: bool,
        /// Another configuration file
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// A diagnostic archive (.tar.gz) without the key, Apple's files or the user's
    #[cfg(unix)]
    Report {
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long)]
        json: bool,
        /// Another configuration file
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// A new machine's preparation, step by step and resumable: runtime, KDK, key, toolchain, XNU, kernel collection,
    /// the update, its cryptexes, the image and its warm-up (crates/cli/src/install/setup.rs)
    #[cfg(unix)]
    Setup {
        /// One JSON line per step event
        #[arg(long)]
        json: bool,
        /// Only this step
        #[arg(long)]
        only: Option<String>,
        /// The KDK's .dmg (or KernelDebugKit.pkg), for kdk.import
        #[arg(long)]
        kdk_file: Option<String>,
        /// Apple's full update package (.zip), for update.unpack
        #[arg(long)]
        update_file: Option<String>,
        /// Whose account macOS has, kept in the configuration (setup.account): own, you make it in macOS's own setup
        /// at the first start; ready, the ready-made account beringia (the warm-up boots, about a quarter of an hour)
        #[arg(long, value_parser = ["own", "ready"])]
        account: Option<String>,
        /// Windows NTFS directory for the unified macos.vhdx system disk (default: %LOCALAPPDATA%\Beringia)
        #[arg(long)]
        disk_dir: Option<String>,
        /// Virtual capacity in GiB for macos.vhdx (default: 256)
        #[arg(long, default_value_t = install::user_disk::DEFAULT_VHDX_GIB)]
        disk_size: u64,
        /// Allocate a fixed-size VHDX upfront instead of dynamic sparse
        #[arg(long)]
        fixed: bool,
        /// Skip creating the Windows .vhdx system disk at the end of setup (GUI creates it directly)
        #[arg(long, hide = true)]
        no_disk: bool,
        /// Another configuration file
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// macOS's updates on the user's system
    #[cfg(unix)]
    #[command(arg_required_else_help = true)]
    Macos {
        #[command(subcommand)]
        command: MacosCommand,
    },
    /// A run's disk, made from the golden image
    #[cfg(unix)]
    #[command(arg_required_else_help = true)]
    Disk {
        #[command(subcommand)]
        command: DiskCommand,
    },
    /// One experiment, as root: boot a fresh copy of the golden image (optionally patched), screenshots, actions and
    /// thread dumps on a timeline, stop, harvest macOS's logs, summary.json (see crates/cli/src/run/experiment.rs)
    #[cfg(unix)]
    #[command(disable_help_flag = true)]
    Experiment {
        /// --note TEXT, --shots T1,T2, --dump P1,P2, --image-patch CMD, --grep REGEX, --settle SECS,
        /// --do SECS:COMMAND, --keep-running
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        options: Vec<String>,
    },
    /// A demonstration run, left running to be watched and used
    #[cfg(unix)]
    #[command(arg_required_else_help = true)]
    Demo {
        #[command(subcommand)]
        command: DemoCommand,
    },
    /// A run's records analysed: TOOL [ARGS] (boot-timeline, ktsum, spinsum, topsum, summary, hcstats, frame-budget,
    /// rates, present-trace; `beringia perf` lists them, `beringia perf TOOL --help` gives a tool's arguments)
    #[command(disable_help_flag = true)]
    Perf {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// The hosted macOS's keyboard, pointer and wheel, as root: key NAME [down|up], text STRING, move X Y,
    /// click [BUTTON] [down|up], scroll DIRECTION [NOTCHES], raw TYPE CODE X Y BUTTONS DOWN, state
    /// (`beringia input --help`); -d DEV, -n (the records printed, not written), --delay MS before the command
    #[cfg(unix)]
    #[command(disable_help_flag = true)]
    Input {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// A run's evidence checked after a boot: TOOL [ARGS] (display-check, readback-ab, display-write-check,
    /// boot-ui-check, fbcheck, logcheck, login-check; `beringia check` lists them, `beringia check TOOL --help` gives
    /// an argparse-style tool's arguments)
    #[command(disable_help_flag = true)]
    Check {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Developer captures
    #[cfg(unix)]
    #[command(arg_required_else_help = true)]
    Debug {
        #[command(subcommand)]
        command: DebugCommand,
    },
    /// The world-switch self-test of the host module, as root (no XNU; supports concurrent multi-instance runs)
    #[cfg(unix)]
    Selftest {
        #[arg(default_value_t = 10)]
        seconds: u32,
        #[arg(default_value_t = 2)]
        cpus: u32,
        #[arg(default_value_t = 50)]
        spin: u32,
        /// Number of concurrent self-test instances (1..4)
        #[arg(long, default_value_t = 1)]
        instances: u32,
    },
    /// Whether a run directory's console copies hold only the run's own bytes (one line for meta.txt)
    #[cfg(unix)]
    ConsoleCheck {
        run_dir: PathBuf,
        run_id: String,
        /// This instance's prefix of the host module's lines (default BERINGIA_LOG_PREFIX, else "beringia0:")
        prefix: Option<String>,
    },
    /// Read or change the user's configuration (~/.config/beringia/config.toml)
    #[command(arg_required_else_help = true)]
    Config {
        /// Another configuration file
        #[arg(long = "config", value_name = "FILE")]
        file: Option<PathBuf>,
        #[command(subcommand)]
        command: settings::ConfigCommand,
    },
    /// The prelinked kernel: the built XNU kernel with Apple's kexts from the KDK and Beringia's (was scripts/kc and
    /// tools/kc's Python)
    #[cfg(unix)]
    #[command(arg_required_else_help = true)]
    Kc {
        #[command(subcommand)]
        command: KcCommand,
    },
    /// XNU: the source at the pinned tag with patches/xnu, the SDK root it compiles against, the kernel (was
    /// scripts/xnu)
    #[cfg(unix)]
    #[command(arg_required_else_help = true)]
    Xnu {
        #[command(subcommand)]
        command: XnuCommand,
    },
    /// The Darwin cross toolchain XNU's build uses (was scripts/toolchain)
    #[cfg(unix)]
    #[command(arg_required_else_help = true)]
    Toolchain {
        #[command(subcommand)]
        command: ToolchainCommand,
    },
    /// Build and check the macOS system image
    #[command(arg_required_else_help = true)]
    Image {
        #[command(subcommand)]
        command: ImageCommand,
    },
}

#[cfg(unix)]
#[derive(Subcommand)]
enum XnuCommand {
    /// Clone XNU at XNU_TAG if needed and apply patches/xnu/series on a fresh branch (beringia)
    Prepare {
        /// Only check that the series applies (in a throwaway worktree)
        #[arg(long)]
        check: bool,
    },
    /// The header-only SDK root XNU compiles against (BERINGIA_FAKEROOT)
    Fakeroot,
    /// Build the x86_64 kernel (KERNEL_CONFIG, default DEVELOPMENT) into BERINGIA_BUILD/xnu
    Build {
        /// The make target (default build; installhdrs for the headers)
        target: Option<String>,
    },
    /// Regenerate patches/xnu from the commits on top of the pinned tag in BERINGIA_XNU_SRC
    Export,
    /// XNU's check that its MIG servers take VM types unsafe (X_server.c ...: their headers read); what
    /// osfmk/mach's `checked` rule runs (was tools/vm_sanitize_enforcement.py)
    #[command(disable_help_flag = true)]
    VmSanitizeCheck {
        #[arg(allow_hyphen_values = true)]
        files: Vec<String>,
    },
}

#[cfg(unix)]
#[derive(Subcommand)]
enum ToolchainCommand {
    /// Make the toolchain: STEP... of deps droidvm refs cctools shims appleclang makeconfig (default: all)
    Setup { steps: Vec<String> },
}

#[cfg(unix)]
#[derive(Subcommand)]
enum KcCommand {
    /// A prelinked kernel from the kernel and KEXTs (bundle names or paths relative to BERINGIA_KDK_EXTENSIONS, in
    /// load order; default pthread), or the closure of bundle identifiers: BERINGIA_BUILD/kc/prelinkedkernel
    Build {
        /// KEXT... are bundle identifiers: link their dependency closure
        #[arg(long)]
        closure: bool,
        kexts: Vec<String>,
    },
    /// The full-system kernel collection a boot loads: scripts/kc/full-system.kexts and Beringia's kexts (built first)
    Full {
        /// Use Beringia's kexts as they are built
        #[arg(long)]
        no_kexts: bool,
        /// Extract Apple kexts directly from a mounted macOS system volume or .kc fileset (KDK-free)
        #[arg(long, value_name = "PATH")]
        from_system: Option<PathBuf>,
    },
    /// Verify KPI ABI after an Apple OTA update, relinking KC or rolling back to the previous Sealed Snapshot
    OtaReconcile {
        #[arg(long)]
        build: String,
        #[arg(long, value_name = "PATH")]
        from_system: PathBuf,
        #[arg(long)]
        root_hash: Option<String>,
    },
    /// Bind one kext's imports through its declared dependencies (KPI aliases renamed); report the rest
    Kpibind {
        /// Exit 1 when a dependency is missing or an import is not exported by one
        #[arg(long)]
        strict: bool,
        /// An unresolved import matching this regular expression does not fail --strict (repeatable)
        #[arg(long, value_name = "REGEX")]
        allow: Vec<String>,
        /// The kext executable (thin or fat)
        kext: PathBuf,
        info_plist: PathBuf,
        /// The KDK's /System/Library/Extensions
        extensions: PathBuf,
        out: PathBuf,
    },
    /// A kext dependency closure in load order (bundle paths relative to EXTENSIONS)
    Deps {
        extensions: PathBuf,
        #[arg(required = true)]
        bundle_ids: Vec<String>,
    },
    /// The empty prelinked kernel: the kernel with the KDK's KPI pseudo-extensions
    Skeleton {
        kernel: PathBuf,
        /// The KDK's System.kext/PlugIns
        kpi_dir: PathBuf,
        out: PathBuf,
    },
}

#[cfg(unix)]
#[derive(Subcommand)]
enum DiskCommand {
    /// Make RUN_ID's disk: a snapshot of the golden image, or a copy; prints its path
    Copy { run_id: String },
    /// The path of RUN_ID's disk, made again from its files if needed (a snapshot is gone after a restart of WSL)
    Attach { run_id: String },
    /// The user's system disk: the attached device holding the APFS container UUID (exit 1: not attached)
    Find { uuid: String },
    /// Remove the configured Windows .vhdx system disk (and any legacy macos.img leftovers) and clear disk config.
    /// Everything in it is gone
    #[cfg(unix)]
    Reset {
        /// Yes, remove it
        #[arg(long)]
        yes: bool,
    },
    /// The configured Windows .vhdx system disk: its path, UUID, device, whether attached
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Create a new Windows .vhdx system disk from the sealed golden image and configure disk.vhdx / disk.uuid
    Create {
        /// Windows NTFS directory for the VHDX (default: %LOCALAPPDATA%\Beringia)
        #[arg(long)]
        dir: Option<String>,
        /// Virtual capacity in GiB (default: 256)
        #[arg(long, default_value_t = install::user_disk::DEFAULT_VHDX_GIB)]
        size: u64,
        /// Allocate full size upfront instead of dynamic sparse
        #[arg(long)]
        fixed: bool,
        /// Filename inside --dir (default: macos.vhdx)
        #[arg(long, default_value = "macos.vhdx")]
        name: String,
        #[arg(long)]
        json: bool,
    },
    /// Losslessly migrate an existing legacy $BERINGIA_WORK/system/macos.img to Windows .vhdx (preserves all Data + Sealed:Yes)
    MigrateVhdx {
        /// Windows NTFS directory for the VHDX (default: %LOCALAPPDATA%\Beringia)
        #[arg(long)]
        dir: Option<String>,
        /// Virtual capacity in GiB (default: max(256, current image size))
        #[arg(long)]
        size: Option<u64>,
        /// Allocate full size upfront instead of dynamic sparse
        #[arg(long)]
        fixed: bool,
        /// Keep legacy $BERINGIA_WORK/system/macos.img after verifying the new .vhdx (default: remove + fstrim)
        #[arg(long)]
        keep_img: bool,
        /// Filename inside --dir (default: macos.vhdx)
        #[arg(long, default_value = "macos.vhdx")]
        name: String,
        #[arg(long)]
        json: bool,
    },
    /// (root) The golden image onto the disk just attached and made (SIZE names it); its UUID recorded
    Init {
        device: String,
        #[arg(long)]
        size: u64,
    },
    /// When disk.grow_pending: macOS's container takes the disk's space (over the console channel)
    Grow,
}

#[cfg(unix)]
#[derive(Subcommand)]
enum MacosCommand {
    /// Install a macOS update over the user's system (macOS off, the disk attached)
    Install {
        /// The update's build, e.g. 25F80
        #[arg(long)]
        build: String,
        /// Apple's full update package (not needed once unpacked)
        #[arg(long)]
        zip: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
}

#[cfg(unix)]
#[derive(Subcommand)]
enum DisplayCommand {
    /// Whether a run can show its desktop (exit 1 with why when not)
    Prereq,
    /// The boot arguments of a desktop run (BERINGIA_DESKTOP_BOOT_ARGS, else the built-in ones)
    BootArgs,
    /// The display side until SIGTERM or SIGINT, then ended in order: DIR TAG [--window-only] [WINDOW-OPTION...]
    #[command(disable_help_flag = true)]
    Side {
        dir: PathBuf,
        tag: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        options: Vec<String>,
    },
}

#[cfg(unix)]
#[derive(Subcommand)]
enum DemoCommand {
    /// Boot with Google Chrome open, as root: [URL] [EXPERIMENT-OPTIONS...] (crates/cli/src/run/demo.rs)
    #[command(disable_help_flag = true)]
    Chrome {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

#[cfg(unix)]
#[derive(Subcommand)]
enum LogarchiveCommand {
    /// Put LOGARCHIVE's files into the store (checked) and leave LOGARCHIVE/refs.tsv; without --apply nothing is
    /// written or deleted
    Store {
        logarchive: String,
        #[arg(long)]
        store: String,
        #[arg(long)]
        apply: bool,
    },
    /// Rebuild LOGARCHIVE in OUT with symlinks into the store, for the unified log's decoder
    Assemble {
        logarchive: String,
        out: String,
        #[arg(long)]
        store: String,
    },
}

#[cfg(unix)]
#[derive(Subcommand)]
enum DebugCommand {
    /// macOS's own logs out of a run's image, as root: launchd's, system.log, crash reports and the unified log
    /// (decoded when BERINGIA_UNIFIEDLOG is there), into the newest run's macos-logs; --clear then empties them in the
    /// image
    Harvest {
        #[arg(long)]
        clear: bool,
        /// The image (default: the newest run's disk, its meta.txt)
        image: Option<String>,
        /// Where the logs go (default: the newest run's macos-logs)
        outdir: Option<String>,
    },
    /// A run's log archive by content: the store is <runs>/../shared/uuidtext/<sha256>, the run's
    /// logarchive/refs.tsv its map
    Logarchive {
        #[command(subcommand)]
        what: LogarchiveCommand,
    },
    /// One boot's window and framebuffer, once a second, while RUNNER (a bash script that starts the window) runs
    BootVisual {
        runner: String,
        #[arg(default_value_t = 330)]
        seconds: u64,
    },
    /// Save the hosted XNU's framebuffer as a PNG (as root): OUT.png (default fb-YYYYmmdd-HHMMSS.png); --series DIR
    /// NAME adds one to DIR's series; --every SECONDS [DIR] keeps adding until it is ended
    Fbshot {
        /// Instance N's framebuffer (default BERINGIA_INSTANCE, else 0)
        #[arg(long, value_name = "N")]
        instance: Option<u32>,
        /// Add one screenshot to the series in DIR as NAME
        #[arg(long, conflicts_with = "every")]
        series: bool,
        /// Keep adding screenshots to the series in DIR every SECONDS
        #[arg(long, value_name = "SECONDS")]
        every: Option<f64>,
        /// OUT.png; DIR NAME with --series; DIR with --every
        out: Vec<String>,
    },
    /// Name user addresses in macOS's dyld shared cache: each ADDR (less --slide), or else a "BERINGIA dump" on stdin
    /// annotated (the slide from its "task image" lines)
    Dyldsym {
        /// The main cache file (dyld_shared_cache_x86_64h); its subcaches and its .map next to it
        cache: String,
        #[arg(long, value_parser = int0)]
        slide: Option<i128>,
        #[arg(value_parser = int0, allow_negative_numbers = true)]
        addr: Vec<i128>,
    },
    /// The XnuCpuMetal plugin's IOSurface flush trace (XNU_CPU_METAL_FLUSH_TRACE) summed up
    FlushTrace { file: String },
    /// The "BERINGIA peek:" lines of a log on stdin as one binary file: OUT; prints its base address and size
    #[command(disable_help_flag = true)]
    Peek2bin {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Legacy screenshot series (BMPs, raw framebuffer dumps) as deduplicated lossless PNGs and frames.tsv
    #[command(subcommand)]
    ShotsToPng(ShotsToPngCommand),
    /// PNGs of beringia-gpud's texture snapshots (BERINGIA_GPUD_SNAP): SNAPDIR [OUTDIR]
    #[cfg(target_os = "linux")]
    #[command(disable_help_flag = true)]
    Snap2png {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// The stress test's checks or its timing tables: checks|timing OUT_DIR (tests/stress/desktop-30min.sh)
    #[command(disable_help_flag = true)]
    StressSummary {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Slid XNU addresses in a log on stdin annotated with symbol+offset, from the unstripped kernel
    Symbolize {
        /// The unstripped kernel (kernel.development.unstripped)
        kernel: String,
        #[arg(long, value_parser = int0, default_value = "0x20000000")]
        slide: i128,
        /// The nm to list its symbols (default: $NM, else /usr/lib/llvm-21/bin/llvm-nm)
        #[arg(long)]
        nm: Option<String>,
    },
    /// A summary of a beringia-gpud trace (BERINGIA_GPUD_TRACE): TRACE [--passes]
    #[cfg(target_os = "linux")]
    #[command(disable_help_flag = true)]
    TraceSummary {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// A process pinned to Linux CPU CPU that keeps returning to user mode for SECONDS, checking its CPU number
    /// (beringia selftest's, BERINGIA_SELFTEST_USER=1): CPU SECONDS
    #[command(disable_help_flag = true)]
    UserReturnCheck {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// The host's VAIL capability bit from tools/debug/vail-probe.bt's output: exit 0 captured, 2 mismatch, 1 otherwise
    VailProbe {
        #[arg(long)]
        log: String,
    },
}

#[cfg(unix)]
#[derive(Subcommand)]
enum ShotsToPngCommand {
    /// Each directory under DIR that holds BMPs: PNGs and frames.tsv, a BMP deleted once its PNG is read back (only
    /// with --apply); --manifest FILE lists each BMP for verify-bmp-manifest
    Bmp {
        #[arg(required = true)]
        dirs: Vec<String>,
        #[arg(long)]
        apply: bool,
        #[arg(long, value_name = "FILE")]
        manifest: Option<String>,
    },
    /// Check a migration's manifest against the PNGs
    VerifyBmpManifest { root: String, manifest: String },
    /// Each NAME.raw with a NAME.geom checked against NAME.png, deleted only when lossless (only with --apply)
    Raw {
        #[arg(required = true)]
        dirs: Vec<String>,
        #[arg(long)]
        apply: bool,
        /// Stop after N I/O errors in a row
        #[arg(long, value_name = "N", value_parser = int10)]
        stop_after_io_errors: Option<i128>,
    },
}

/// An integer as Python's int(text, 0) reads it: 0x, 0o, 0b or decimal.
#[cfg(unix)]
fn int0(s: &str) -> Result<i128, String> {
    match beringia_perf::py::parse_int(s, true) {
        beringia_perf::py::Int::Ok(v) => Ok(v),
        _ => Err(format!("invalid int value: {s:?}")),
    }
}

/// An integer as Python's int(text) reads it.
#[cfg(unix)]
fn int10(s: &str) -> Result<i128, String> {
    match beringia_perf::py::parse_int(s, false) {
        beringia_perf::py::Int::Ok(v) => Ok(v),
        _ => Err(format!("invalid int value: {s:?}")),
    }
}

#[cfg(unix)]
#[derive(Subcommand)]
enum HostCommand {
    /// Build (unless BERINGIA_NO_BUILD=1) and load the resident `beringia_host` and `beringia_xnu` modules
    Load,
    /// Unload `beringia_xnu` and `beringia_host` (refuses while any instance is active)
    Unload,
    /// Verify or auto-rebuild `beringia_host.ko` / `beringia_xnu.ko` against the running WSL2 kernel (v0.5.0)
    EnsureModules {
        /// Build missing WSL2 kernel headers via `beringia setup --only runtime.link` when not pre-bundled
        #[arg(long)]
        build_headers: bool,
        #[arg(long)]
        json: bool,
    },
}

#[cfg(unix)]
#[derive(Subcommand)]
enum AppsCommand {
    /// List installed macOS applications (`/Applications`, `/System/Applications`, `~/Applications`)
    List {
        #[arg(long)]
        json: bool,
    },
    /// Convert a guest macOS `.icns` icon file directly to a Windows `.ico` file
    Icon {
        /// Guest path to the `.icns` file inside macOS
        guest_icns: String,
        /// Output `.ico` file path on WSL/Windows
        out_ico: PathBuf,
    },
    /// Batch-export 64x64 PNG + Windows `.ico` icons for all installed macOS apps into a directory
    Icons {
        /// Output directory path on WSL/Windows
        out_dir: PathBuf,
    },
}

#[cfg(unix)]
#[derive(Subcommand)]
enum JobsCommand {
    /// List detached background jobs
    List {
        #[arg(long)]
        json: bool,
    },
    /// Show the log output of a detached job
    Logs { id: String },
    /// Stop a running detached job
    Kill { id: String },
}

#[cfg(unix)]
#[derive(Subcommand)]
enum UsbCommand {
    /// List connected Windows USB devices (highlights iPhone/iPad Apple Mobile devices)
    List {
        #[arg(long)]
        json: bool,
    },
    /// Attach a Windows USB device by BUSID (e.g. `1-4`), `VID:PID`, or `iphone`
    Attach {
        selector: String,
        #[arg(long)]
        distro: Option<String>,
        #[arg(long)]
        auto_attach: bool,
    },
    /// Detach a USB device by BUSID
    Detach { busid: String },
}

#[cfg(unix)]
#[derive(Subcommand)]
enum NetCommand {
    /// The address, dnsmasq, forwarding and NAT; the Windows folders' smbd when their prepare has run
    Up,
    /// All of it removed; forwarding put back once no instance's link is up
    Down,
    /// The device, dnsmasq, the leases and NAT
    Status,
}

#[derive(Subcommand)]
enum ImageCommand {
    /// Mount a system image as macOS sees it, as root in a private mount namespace (unshare -m): read-only, a
    /// container's System volume with its Data volume over the firmlinks and Preboot; -o readwrite, its Data volume
    /// alone; -u MOUNTPOINT unmounts it and everything below
    #[cfg(unix)]
    Mount {
        #[arg(short = 'o', default_value = "ro")]
        opt: String,
        /// Unmount MOUNTPOINT and everything below it
        #[arg(short = 'u')]
        unmount: bool,
        /// IMAGE MOUNTPOINT, or MOUNTPOINT with -u
        #[arg(num_args = 1..=2, required = true)]
        paths: Vec<String>,
    },
    /// Read Apple's manifest of the system volume
    #[command(arg_required_else_help = true)]
    Manifest {
        #[command(subcommand)]
        command: ManifestCommand,
    },
    /// Compare a tree with Apple's manifest: exit 0 when they agree, 1 when they differ, 2 when it could not be done
    #[cfg(unix)]
    #[command(arg_required_else_help = true)]
    Audit {
        /// The manifest as a full update carries it (*.dmg.aea.x86.mtree)
        #[arg(long, value_name = "FILE")]
        manifest: PathBuf,
        /// Write every finding here, as JSON
        #[arg(long, value_name = "FILE")]
        json: Option<PathBuf>,
        /// Count extended attributes too
        #[arg(long)]
        xattrs: bool,
        /// Leave this path out with all below it (from the root, without a leading slash); may be given again
        #[arg(long, value_name = "PATH")]
        ignore: Vec<String>,
        /// The tree: a mounted system volume, or a staged root
        root: PathBuf,
    },
    /// Write an update's system payload (payloadv2: payload.NNN and links.txt) into a directory; exit 1 on an error
    #[cfg(unix)]
    #[command(arg_required_else_help = true)]
    Extract {
        /// Put before each extended attribute's name (linux-apfs-rw: osx.)
        #[arg(long, value_name = "PREFIX", default_value = "osx.")]
        xattr_prefix: String,
        /// Set owners (as root)
        #[arg(long)]
        owners: bool,
        /// Write the BSD flags here, one "INODE FLAGS" line per inode, for the step that sets them offline
        #[arg(long, value_name = "FILE")]
        flags: Option<PathBuf>,
        /// Write only this directory of the payload, as the root (e.g. System/Library/Templates/Data)
        #[arg(long, value_name = "PATH")]
        subtree: Option<String>,
        /// The update's payloadv2 directory, or one Apple Archive (its firmlinks_payload)
        payload: PathBuf,
        /// Where to write: the mounted volume's root
        root: PathBuf,
    },
    /// Gather the cryptexes' files for the native image (beringia image build CRYPTEX1): the restored images and
    /// the update's root hashes, trust caches and ticket
    #[command(arg_required_else_help = true)]
    Cryptex1 {
        /// The update's AssetData/boot/Firmware
        #[arg(long, value_name = "DIR")]
        firmware: PathBuf,
        /// Where RawImagePatch's os.dmg and app.dmg are
        #[arg(long, value_name = "DIR")]
        restored: PathBuf,
        /// The CRYPTEX1 directory to write
        out: PathBuf,
    },
    /// Expand a member of an Apple package into a directory (the KDK: KDK.pkg, KDK_SDK.pkg); exit 1 on an error
    #[cfg(unix)]
    #[command(arg_required_else_help = true)]
    PkgExpand {
        /// The package (xar), e.g. KernelDebugKit.pkg
        pkg: PathBuf,
        /// The member whose Payload to expand, e.g. KDK.pkg
        member: String,
        /// Where to write
        out: PathBuf,
    },
    /// Write the OS cryptex's dyld shared cache from an update's image patch under a root (System/Library/dyld/...),
    /// for the bootstrap system that restores the cryptexes (beringia image cryptexes); exit 1 on an error
    #[command(arg_required_else_help = true)]
    DyldCache {
        /// The update's AssetData/payloadv2/image_patches/cryptex-system-x86_64
        patch: PathBuf,
        /// Where to write
        out: PathBuf,
    },
    /// The volumes of an APFS container image or device, read without mounting it: name, role, volume group; exit 1
    /// when --require, --at or --boot-group does not hold or the container cannot be read
    #[command(arg_required_else_help = true)]
    Volumes {
        /// As JSON
        #[arg(long, conflicts_with_all = ["require", "at", "boot_group"])]
        json: bool,
        /// Print nothing, and exit 1 unless the container has a volume of each ROLE (system, data, preboot, vm, ...)
        #[arg(long, value_name = "ROLE,...", value_delimiter = ',', conflicts_with_all = ["at", "boot_group"])]
        require: Option<Vec<String>>,
        /// Print nothing, and exit 1 unless the first slots hold volumes of these roles in this order (slot N is the
        /// volume linux-apfs-rw mounts with vol=N)
        #[arg(long, value_name = "ROLE,...", value_delimiter = ',', conflicts_with = "boot_group")]
        at: Option<Vec<String>>,
        /// Print the UUID of the volume group of the one system volume: what a Mac's booter names as boot-uuid
        #[arg(long)]
        boot_group: bool,
        /// The container: an image file or a device
        image: PathBuf,
    },
    /// Make the golden image a warm one, as root (was beringia image warm): COLD_IMAGE copied, the account and
    /// settings written, booted and logged in until a boot finds no first-time work, checked, sealed; exit 1 when it
    /// does not converge or a check fails (nothing sealed)
    #[cfg(unix)]
    Warm {
        /// The container image setup's image.build made
        cold: PathBuf,
        /// The golden image to write (with .provenance and .sha256 beside it)
        out: PathBuf,
    },
    /// Make the golden image of an install whose user sets macOS up themselves, as root: COLD_IMAGE copied, the
    /// hosted settings and the Metal bundle written, no account, sealed. Nothing boots (about a minute)
    #[cfg(unix)]
    Prepare {
        /// The container image setup's image.build made
        cold: PathBuf,
        /// The golden image to write (with .provenance and .sha256 beside it)
        out: PathBuf,
    },
    /// Restore the update's OS and App cryptex images with macOS's own RawImagePatch in one bootstrap boot, as root (was
    /// beringia image cryptexes): ASSETS/cryptex1 from ASSETS/ota/AssetData
    #[cfg(unix)]
    Cryptexes {
        /// Default BERINGIA_ASSETS
        assets: Option<PathBuf>,
    },
    /// Convert an unsealed (`Sealed: No`) macOS APFS container image into an Apple-native `Sealed: Yes` SSV with a
    /// `Recovery` volume and >= 80 GiB sparse capacity while preserving 100% of the Data volume (enables built-in
    /// macOS Software Update), as root
    #[cfg(unix)]
    Reseal {
        /// Target APFS container image or block device (default: configured Windows .vhdx attached device)
        #[arg(long)]
        disk: Option<PathBuf>,
        /// Assets directory holding `ota/` and `ota-state.json` (default: BERINGIA_ASSETS)
        #[arg(long)]
        assets: Option<PathBuf>,
        /// Skip creating `<disk>.pre-reseal.bak` before resealing
        #[arg(long)]
        no_backup: bool,
        /// Emit newline-delimited JSON progress events and final JSON report
        #[arg(long)]
        json: bool,
    },
    /// The system image in macOS's native layout from an update's payload, as root (was beringia image build): a
    /// new container OUTPUT, the system that restores the cryptexes (--bootstrap), or an update over the user's own
    /// container (--update: System written anew, the user's Data kept); exit 1 on an error
    #[cfg(unix)]
    Build {
        /// The new container's size (truncate -s; default 80G sparse for native Apple Software Update headroom)
        #[arg(long, default_value = "128G")]
        size: String,
        /// The bootstrap system: CRYPTEX1 is the OS cryptex's dyld cache (beringia image dyld-cache), no cryptex1
        #[arg(long, conflicts_with = "update")]
        bootstrap: bool,
        /// Over the user's own container (a device or an image file), macOS shut down
        #[arg(long)]
        update: bool,
        /// The update's AssetData/payloadv2
        payload: PathBuf,
        /// Preboot's cryptex1 files (beringia image cryptex1), or with --bootstrap the dyld cache's directory
        cryptex1: PathBuf,
        /// The container to write
        out: PathBuf,
    },
    /// Flags of one volume's inodes in an unmounted container (the image build's; never a mounted one): --from LIST
    /// ORs each "INODE FLAGS" line's flags into that inode's bsd_flags, --dirs FLAGS into every directory's
    /// internal_flags; exit 1 on an error, with nothing written for an inode not in the volume
    #[cfg(unix)]
    InodeFlags {
        /// "INODE FLAGS" lines (beringia image extract --flags)
        #[arg(long, conflicts_with = "dirs", required_unless_present = "dirs")]
        from: Option<PathBuf>,
        /// The flags for every directory (0x8000: INODE_NO_RSRC_FORK)
        #[arg(long)]
        dirs: Option<String>,
        /// The container image
        image: PathBuf,
        /// The volume, as `beringia image volumes` numbers them
        volume: usize,
    },
    /// OR FLAGS into the flags word of every extended attribute named NAME in one volume of an unmounted container
    #[cfg(unix)]
    XattrFlags {
        image: PathBuf,
        volume: usize,
        name: String,
        flags: String,
    },
    /// The paths an update's firmlinks_payload makes firmlinks, one a line
    Firmlinks {
        /// AssetData/payloadv2/firmlinks_payload
        payload: PathBuf,
    },
    /// Change a mounted system image for a run, the mount point last (it fits `beringia experiment --image-patch`,
    /// which appends it); exit 1 on an error
    #[cfg(unix)]
    #[command(arg_required_else_help = true)]
    Patch {
        #[command(subcommand)]
        command: PatchCommand,
    },
}

#[cfg(unix)]
#[derive(Subcommand)]
enum PatchCommand {
    /// A file or a tree into the image, root:wheel, without group or other write; an existing DEST is replaced
    CopyInto {
        /// The file or the directory to copy
        src: PathBuf,
        /// Where in the image: an absolute path without ..
        dest: String,
        /// The mounted volume
        mount: PathBuf,
    },
    /// beringia-chand, macOS's end of the console channel, and its LaunchDaemon org.beringia.chand
    ChanDaemon {
        /// Who a session that names no user runs as (default: the image's account, the one its user made or the
        /// warmed image's beringia; root while there is none yet)
        #[arg(long)]
        user: Option<String>,
        /// cargo xtask macos chand's beringia-chand
        program: PathBuf,
        /// The mounted volume
        mount: PathBuf,
    },
    /// A program allowed a TCC service by path (a probe's ScreenCapture), in the system database or with --user the
    /// account's (made from the system's)
    TccGrant {
        /// The account's database, which tccd reads for a client in the user's session
        #[arg(long)]
        user: bool,
        /// kTCCService...
        service: String,
        /// The program's path in macOS
        client: String,
        /// The mounted volume
        mount: PathBuf,
    },
    /// A probe's program and its launchd job (log /var/tmp/LABEL.log): [--agent | --aqua | --session NAME]
    /// [--keepalive | --interval SECONDS] LABEL PROGRAM [ARG...] MNT
    ProbeDaemon {
        #[arg(
            trailing_var_arg = true,
            allow_hyphen_values = true,
            required = true,
            value_name = "WORDS"
        )]
        words: Vec<String>,
    },
    /// beringia-mount, which mounts BeringiaFS's drives at boot, as the LaunchDaemon org.beringia.fs: PROGRAM DRIVE... MNT
    FsMount {
        /// Whose the mounted drives are (default: the image's account)
        #[arg(long)]
        user: Option<String>,
        /// Skip cleanly when the image has no user account yet (first-boot Setup Assistant)
        #[arg(long)]
        if_account: bool,
        /// cargo xtask macos fs-mount's beringia-mount
        program: PathBuf,
        /// The drives, then the mounted volume
        #[arg(required = true, num_args = 2.., value_name = "DRIVE... MNT")]
        words: Vec<String>,
    },
    /// The Windows folders beringia-share.sh shares, mounted at boot (LaunchDaemon org.beringia.windows-share)
    WindowsShare {
        /// Whose the mounted folders are (default: the image's account; it must exist)
        #[arg(long)]
        user: Option<String>,
        /// share-mount.sh (default: the tree's tools/net/share-mount.sh)
        #[arg(long)]
        script: Option<PathBuf>,
        /// The instance's client.conf (beringia-share.sh prepare)
        conf: PathBuf,
        /// The mounted volume
        mount: PathBuf,
    },
    /// launchd's override of each LABEL, as `launchctl disable` writes it: disabled, --enable enabled, --undo none
    LaunchdDisabled {
        /// No override (an empty file is removed)
        #[arg(long, conflicts_with = "enable")]
        undo: bool,
        /// Enabled although the job's plist says Disabled
        #[arg(long)]
        enable: bool,
        /// A user's domains (disabled.UID.plist) instead of the system's
        #[arg(long)]
        user: Option<u32>,
        /// The labels, then the mounted volume
        #[arg(required = true, num_args = 2.., value_name = "LABEL... MNT")]
        words: Vec<String>,
    },
    /// The system settings the hosted macOS needs (sysctl, keyboard type, no sleep, no screen saver, the agents that
    /// spin without Bluetooth off); BERINGIA_DISABLE_ICONSERVICES=1 also turns iconservicesagent off
    HostedSettings {
        /// The mounted volume
        mount: PathBuf,
    },
    /// The account with automatic login: [NAME PASSWORD UID] MNT (default beringia / beringia / 501); the user
    /// template is read under BERINGIA_SYSTEM_ROOT when MNT is a container's Data volume
    GuiUser {
        #[arg(required = true, num_args = 1..=4, value_name = "[NAME PASSWORD UID] MNT")]
        words: Vec<String>,
    },
    /// Remote Login (sshd) on; with --key the key for the account and keys only
    RemoteLogin {
        /// A public key file (.pub) for the account's authorized_keys
        #[arg(long)]
        key: Option<PathBuf>,
        /// Keep password logins with a key too
        #[arg(long)]
        allow_passwords: bool,
        /// The account
        #[arg(long, default_value = "beringia")]
        user: String,
        /// The mounted volume
        mount: PathBuf,
    },
    /// beringia-displays-agent, the borderless windows' end in macOS, and its LaunchAgent org.beringia.displays
    DisplaysAgent {
        /// The account whose Spaces span the displays (default: the image's account, the one its user made or the
        /// warmed image's beringia; none yet: set on the next start)
        #[arg(long)]
        user: Option<String>,
        /// cargo xtask macos's beringia-displays-agent
        program: PathBuf,
        /// The mounted volume
        mount: PathBuf,
    },
    /// Unified beringia-agent inside BeringiaAgent.app (replaces chand, fs-mount, displays-agent, awake, nosaver)
    GuestAgent {
        /// Account for console sessions, BeringiaFS mounts, and Spaces (default: image's account, else root)
        #[arg(long)]
        user: Option<String>,
        /// Comma-separated Windows drive names to mount via BeringiaFS (e.g. C,D,E)
        #[arg(long)]
        drives: Option<String>,
        /// Enable versioned idempotent background daemon trimming (`beringia-trim`, v0.4.0)
        #[arg(long)]
        trim: bool,
        /// Sync macOS timezone to the given IANA timezone name (e.g. Asia/Shanghai, v0.4.0)
        #[arg(long)]
        tz: Option<String>,
        /// cargo xtask macos guest-agent's beringia-agent
        program: PathBuf,
        /// The mounted volume
        mount: PathBuf,
    },
}

#[derive(Subcommand)]
#[cfg(unix)]
enum DiagnosticsCommand {
    /// Export redacted config, system/GPU info, and recent logs to a `.zip` file
    Export {
        /// Output zip path (default: `$BERINGIA_WORK/beringia-diag-YYYYMMDD-HHMMSS.zip`)
        out: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum ManifestCommand {
    /// One line per entry: type, inode, path
    List {
        /// The manifest as a full update carries it (*.dmg.aea.x86.mtree)
        file: PathBuf,
    },
}

/// Expand WSL-style `beringia [-i N] -- <cmd> [args...]` into `beringia [-i N] exec -- <cmd> [args...]` (ADR 0020).
fn expand_exec_shorthand(args: Vec<std::ffi::OsString>) -> Vec<std::ffi::OsString> {
    let mut i = 1; // skip argv[0]
    while i < args.len() {
        let s = args[i].to_string_lossy();
        if s == "--" {
            if i + 1 < args.len() {
                let mut out = Vec::with_capacity(args.len() + 1);
                out.extend_from_slice(&args[..i]);
                out.push(std::ffi::OsString::from("exec"));
                out.extend_from_slice(&args[i..]);
                return out;
            }
            return args;
        }
        if matches!(s.as_ref(), "-i" | "--instance" | "--chan" | "--wait" | "--idle") {
            i += 2;
            continue;
        }
        if s.starts_with("--instance=")
            || s.starts_with("--chan=")
            || s.starts_with("--wait=")
            || s.starts_with("--idle=")
        {
            i += 1;
            continue;
        }
        break;
    }
    args
}

pub fn main() -> ExitCode {
    // `beringia input ARGS`: the arguments are the tool's, read as tools/input/inject.py read them (its -i too, which
    // clap would take for the global one)
    #[cfg(unix)]
    {
        let args: Vec<_> = std::env::args_os().skip(1).map(|a| a.into_string()).collect();
        if let Some(Ok(first)) = args.first() {
            if first == "input" && args.iter().all(Result::is_ok) {
                let args: Vec<String> = args.into_iter().skip(1).flatten().collect();
                return run_input(&args, None);
            }
        }
    }
    let cli = Cli::parse_from(expand_exec_shorthand(std::env::args_os().collect()));
    #[cfg(unix)]
    let inst_flag = cli.instance;
    #[cfg(unix)]
    let target = || chan::Target::new(inst_flag, cli.chan.clone(), cli.wait, cli.idle);
    let done = match cli.command {
        Command::Env { shell } => {
            #[cfg(unix)]
            if let Some(i) = inst_flag {
                std::env::set_var("BERINGIA_INSTANCE", i.to_string());
            }
            settings::env(shell)
        }
        #[cfg(unix)]
        Command::Exec {
            user,
            cwd,
            env,
            tty,
            no_stdin,
            command,
        } => target().and_then(|t| {
            chan::session::cmd_exec(&t, &command, &env, user.as_deref(), cwd.as_deref(), tty, no_stdin)
                .map(ExitCode::from)
        }),
        #[cfg(unix)]
        Command::Console { user, cwd } => {
            target().and_then(|t| chan::session::cmd_console(&t, user.as_deref(), cwd.as_deref()).map(ExitCode::from))
        }
        #[cfg(unix)]
        Command::Ping => target().and_then(|t| chan::session::cmd_ping(&t).map(ExitCode::from)),
        #[cfg(unix)]
        Command::Mux { ready_fd } => target().and_then(|t| match chan::mux::cmd_mux(&t, ready_fd) {
            Ok(code) => Ok(ExitCode::from(code as u8)),
            Err(e) => Err((255, e)),
        }),
        #[cfg(unix)]
        Command::Boot {
            seconds,
            cpus,
            linux_cpu,
            ram,
            low_ram,
        } => {
            if let Some(i) = inst_flag {
                std::env::set_var("BERINGIA_INSTANCE", i.to_string());
            }
            let ov = run::boot::BootOverrides {
                cpus,
                linux_cpu,
                ram,
                low_ram,
            };
            with_env(|env, sys| run::boot::boot(env, sys, seconds, &ov).map(|()| ExitCode::SUCCESS))
        }
        #[cfg(unix)]
        Command::Ps { json } => {
            let sys = run::sys::Sys::from_env();
            run::ctl::cmd_ps(&sys, json)
                .map(|()| ExitCode::SUCCESS)
                .map_err(|e| (1, format!("error: {e}")))
        }
        #[cfg(unix)]
        Command::Host { command } => match command {
            HostCommand::Load => with_env(|env, sys| run::ctl::cmd_host_load(env, sys).map(|()| ExitCode::SUCCESS)),
            HostCommand::Unload => {
                let sys = run::sys::Sys::from_env();
                run::ctl::cmd_host_unload(&sys)
                    .map(|()| ExitCode::SUCCESS)
                    .map_err(|e| (1, format!("error: {e}")))
            }
            HostCommand::EnsureModules { build_headers, json } => with_env(|env, sys| {
                let rep = run::common::ensure_modules(env, sys, build_headers)?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&rep).unwrap_or_else(|_| "{}".into()));
                } else {
                    println!(
                        "kernel={} kdir_ready={} rebuilt={} host_ko={} loader_ko={}",
                        rep.kernel_release,
                        rep.kdir_ready,
                        rep.rebuilt,
                        rep.host_vermagic.as_deref().unwrap_or("missing"),
                        rep.loader_vermagic.as_deref().unwrap_or("missing"),
                    );
                }
                Ok(if rep.kdir_ready {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::from(1)
                })
            }),
        },
        #[cfg(unix)]
        Command::Net { what } => {
            if let Some(i) = inst_flag {
                std::env::set_var("BERINGIA_INSTANCE", i.to_string());
            }
            with_env(|env, sys| {
                let out = match what {
                    NetCommand::Up => run::net::up(env, sys),
                    NetCommand::Down => run::net::down(env, sys),
                    NetCommand::Status => run::net::status(env, sys),
                }?;
                println!("{out}");
                Ok(ExitCode::SUCCESS)
            })
        }
        #[cfg(unix)]
        Command::Stop { run: true, unload, .. } => {
            if let Some(i) = inst_flag {
                std::env::set_var("BERINGIA_INSTANCE", i.to_string());
            }
            with_env(|env, sys| run::stop::stop(env, sys, unload).map(|()| ExitCode::SUCCESS))
        }
        #[cfg(unix)]
        Command::Stop { run: false, json, .. } => desktop::runner::again_as_root()
            .map_err(|e| (1, e))
            .map(|()| ExitCode::from(desktop::runner::cmd_stop(instance(cli.instance), json) as u8)),
        #[cfg(unix)]
        Command::Start { json } => desktop::runner::again_as_root().map_err(|e| (1, e)).map(|()| {
            let asked = cli.instance.is_some() || std::env::var_os("BERINGIA_INSTANCE").is_some();
            ExitCode::from(desktop::runner::cmd_start(instance(cli.instance), asked, json) as u8)
        }),
        #[cfg(unix)]
        Command::Status { json } => Ok(ExitCode::from(
            desktop::runner::cmd_status(instance(cli.instance), json) as u8,
        )),
        #[cfg(unix)]
        Command::Desktop { stop, window_args } => with_env(|env, sys| {
            if window_args {
                desktop::desktop::window_args(env)
            } else {
                desktop::desktop::desktop(env, sys, stop)
            }
            .map(|c| ExitCode::from(c as u8))
        }),
        #[cfg(unix)]
        Command::Phases {
            timeout,
            wait_for_setup,
            limit_from_modules,
            print_guest,
        } => {
            if print_guest {
                print!("{}", desktop::phases::GUEST);
                Ok(ExitCode::SUCCESS)
            } else {
                Ok(ExitCode::from(desktop::phases::watch(
                    instance(cli.instance),
                    timeout,
                    wait_for_setup,
                    limit_from_modules,
                    &mut std::io::stdout(),
                ) as u8))
            }
        }
        #[cfg(unix)]
        Command::Display { command } => match command {
            DisplayCommand::Prereq => with_env(|env, _| desktop::display::prereq(env).map(|()| ExitCode::SUCCESS)),
            DisplayCommand::BootArgs => with_env(|env, _| {
                println!("{}", desktop::display::boot_args(env));
                Ok(ExitCode::SUCCESS)
            }),
            DisplayCommand::Side { dir, tag, options } => {
                with_env(|env, _| desktop::display::run_side(env, &dir, &tag, &options).map(|()| ExitCode::SUCCESS))
            }
        },
        #[cfg(unix)]
        Command::Stats { .. } => Ok(ExitCode::from(panel::stats::run(instance(cli.instance)) as u8)),
        #[cfg(unix)]
        Command::Logs { follow, n, .. } => {
            let base = match std::env::var("BERINGIA_RUNS_DIR") {
                Ok(d) if !d.is_empty() => PathBuf::from(d),
                _ => beringia_core::Env::load(&settings::repo_root())
                    .ok()
                    .and_then(|e| e.get("BERINGIA_RUNS_DIR").map(PathBuf::from))
                    .unwrap_or_default(),
            };
            panel::logs::run(&base, follow.as_deref(), n, &mut std::io::stdout())
                .map(|c| ExitCode::from(c as u8))
                .map_err(|e| (1, e))
        }
        #[cfg(unix)]
        Command::Gpus { json } => with_env(|env, _| {
            let dzn_icd = PathBuf::from(env.get("BERINGIA_WORK").unwrap_or("")).join("gpu/dzn/dzn_icd.json");
            let gpus = crate::diagnostics::list_gpus(dzn_icd.is_file().then_some(dzn_icd.as_path()));
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&gpus).unwrap_or_else(|_| "[]".into())
                );
            } else if gpus.is_empty() {
                println!("no hardware GPUs found (software fallback)");
            } else {
                for g in &gpus {
                    println!("{}  [{}]  {}  ({})", g.id, g.kind, g.name, g.driver);
                }
            }
            Ok(ExitCode::SUCCESS)
        }),
        #[cfg(unix)]
        Command::Diagnostics { command } => match command {
            DiagnosticsCommand::Export { out } => with_env(|env, _| {
                let work = PathBuf::from(env.get("BERINGIA_WORK").unwrap_or("/tmp"));
                let cfg = beringia_core::env::config_path();
                let path = crate::diagnostics::export_bundle(&work, &cfg, out.as_deref())?;
                println!("{}", path.display());
                Ok(ExitCode::SUCCESS)
            }),
        },
        #[cfg(unix)]
        Command::Apps { command } => match command {
            AppsCommand::List { json } => crate::apps::list_apps(Some(instance(cli.instance)))
                .map(|apps| {
                    if json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&apps).unwrap_or_else(|_| "[]".into())
                        );
                    } else {
                        for a in &apps {
                            println!("{}\t{}\t{}\t{}", a.name, a.bundle_id, a.version, a.path);
                        }
                    }
                    ExitCode::SUCCESS
                })
                .map_err(|e| (1, e)),
            AppsCommand::Icon { guest_icns, out_ico } => {
                crate::apps::export_icon(Some(instance(cli.instance)), &guest_icns, &out_ico)
                    .map(|()| {
                        println!("{}", out_ico.display());
                        ExitCode::SUCCESS
                    })
                    .map_err(|e| (1, e))
            }
            AppsCommand::Icons { out_dir } => crate::apps::export_all_icons(Some(instance(cli.instance)), &out_dir)
                .map(|n| {
                    println!("{n}");
                    ExitCode::SUCCESS
                })
                .map_err(|e| (1, e)),
        },
        #[cfg(unix)]
        Command::Launch { target } => crate::apps::launch_app(Some(instance(cli.instance)), &target)
            .map(|()| ExitCode::SUCCESS)
            .map_err(|e| (1, e)),
        #[cfg(unix)]
        Command::InstallApp { path } => crate::apps::install_app(Some(instance(cli.instance)), &path)
            .map(|msg| {
                if !msg.is_empty() {
                    println!("{msg}");
                }
                ExitCode::SUCCESS
            })
            .map_err(|e| (1, e)),
        #[cfg(unix)]
        Command::Suspend { json } => {
            let sys = run::sys::Sys::from_env();
            let id = instance(cli.instance);
            run::ctl::suspend(&sys, id)
                .map(|()| {
                    if json {
                        println!(r#"{{"state":"suspended","instance":{id}}}"#);
                    } else {
                        println!("instance {id} suspended");
                    }
                    ExitCode::SUCCESS
                })
                .map_err(|e| (1, e))
        }
        #[cfg(unix)]
        Command::Resume { json } => {
            let sys = run::sys::Sys::from_env();
            let id = instance(cli.instance);
            run::ctl::resume(&sys, id)
                .map(|()| {
                    if json {
                        println!(r#"{{"state":"running","instance":{id}}}"#);
                    } else {
                        println!("instance {id} resumed");
                    }
                    ExitCode::SUCCESS
                })
                .map_err(|e| (1, e))
        }
        #[cfg(unix)]
        Command::Run { detach, json, command } => with_env(|env, _| {
            let id = instance(cli.instance);
            if detach {
                let work = PathBuf::from(env.get("BERINGIA_WORK").unwrap_or("/tmp"));
                let rec = crate::jobs::spawn_detached(&work, id, &command)?;
                if json {
                    println!("{}", serde_json::to_string(&rec).unwrap_or_default());
                } else {
                    println!("{} (pid {}, log {})", rec.id, rec.pid, rec.log_path);
                }
                Ok(ExitCode::SUCCESS)
            } else {
                let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("beringia"));
                let st = std::process::Command::new(exe)
                    .args(["-i", &id.to_string(), "exec", "--"])
                    .args(&command)
                    .status()
                    .map_err(|e| format!("beringia exec: {e}"))?;
                Ok(ExitCode::from(st.code().unwrap_or(1) as u8))
            }
        }),
        #[cfg(unix)]
        Command::Jobs { command } => with_env(|env, _| {
            let work = PathBuf::from(env.get("BERINGIA_WORK").unwrap_or("/tmp"));
            match command {
                JobsCommand::List { json } => {
                    let jobs = crate::jobs::list_jobs(&work);
                    if json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&jobs).unwrap_or_else(|_| "[]".into())
                        );
                    } else if jobs.is_empty() {
                        println!("no detached jobs");
                    } else {
                        for j in &jobs {
                            println!(
                                "{}\t{}\tpid={}\tinst={}\t{}",
                                j.id,
                                if j.running { "running" } else { "exited" },
                                j.pid,
                                j.instance,
                                j.command.join(" ")
                            );
                        }
                    }
                    Ok(ExitCode::SUCCESS)
                }
                JobsCommand::Logs { id } => {
                    print!("{}", crate::jobs::read_job_log(&work, &id)?);
                    Ok(ExitCode::SUCCESS)
                }
                JobsCommand::Kill { id } => {
                    crate::jobs::kill_job(&work, &id)?;
                    println!("stopped {id}");
                    Ok(ExitCode::SUCCESS)
                }
            }
        }),
        #[cfg(unix)]
        Command::Usb { command } => match command {
            UsbCommand::List { json } => crate::usb::list_devices()
                .map(|devs| {
                    if json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&devs).unwrap_or_else(|_| "[]".into())
                        );
                    } else if devs.is_empty() {
                        println!("no USB devices found");
                    } else {
                        for d in &devs {
                            let tag = if d.apple_mobile { " [Apple Mobile]" } else { "" };
                            println!("{}\t{}\t{}\t{}{tag}", d.busid, d.vid_pid, d.state, d.description);
                        }
                    }
                    ExitCode::SUCCESS
                })
                .map_err(|e| (1, e)),
            UsbCommand::Attach {
                selector,
                distro,
                auto_attach,
            } => crate::usb::attach_device(&selector, distro.as_deref(), auto_attach)
                .map(|d| {
                    println!("attached {} ({} {})", d.busid, d.vid_pid, d.description);
                    ExitCode::SUCCESS
                })
                .map_err(|e| (1, e)),
            UsbCommand::Detach { busid } => crate::usb::detach_device(&busid)
                .map(|()| {
                    println!("detached {busid}");
                    ExitCode::SUCCESS
                })
                .map_err(|e| (1, e)),
        },
        #[cfg(unix)]
        Command::Doctor { json, config } => Ok(ExitCode::from(
            host_check::doctor::cmd_doctor(config.as_deref(), json) as u8
        )),
        #[cfg(unix)]
        Command::Report { out, json, config } => {
            host_check::report::cmd_report(out.as_deref(), config.as_deref(), json)
                .map(|c| ExitCode::from(c as u8))
                .map_err(|e| (1, e))
        }
        #[cfg(unix)]
        Command::Setup {
            json,
            only,
            kdk_file,
            update_file,
            account,
            disk_dir,
            disk_size,
            fixed,
            no_disk,
            config,
        } => {
            if let Some(f) = &config {
                std::env::set_var("BERINGIA_CONFIG", f);
            }
            let recorded = if let Some(mode) = &account {
                let path = beringia_core::env::config_path();
                install::setup::record_account(&path, mode, beringia_core::env::linux_cpus())
            } else {
                // the mode found is kept: a warm-up that fails must not change whose account this install has
                let found = beringia_core::Env::load(&settings::repo_root())
                    .ok()
                    .and_then(|e| e.get("BERINGIA_ACCOUNT_MODE").map(str::to_string))
                    .unwrap_or_default();
                install::setup::keep_account(
                    &beringia_core::env::config_path(),
                    &found,
                    beringia_core::env::linux_cpus(),
                )
                .map(|_| ())
            };
            let a = install::setup::Args {
                json,
                only,
                kdk_file,
                update_file,
                disk_dir,
                disk_size_gib: disk_size,
                disk_fixed: fixed,
                no_disk,
            };
            match recorded {
                Err(e) => Err((2, e)),
                Ok(()) => with_env(|env, _| Ok(ExitCode::from(install::setup::cmd_setup(env, &a) as u8))),
            }
        }
        #[cfg(unix)]
        Command::Macos {
            command: MacosCommand::Install { build, zip, json },
        } => {
            if install::euid() != 0 {
                // the restore's boot and the System volume's writing are root's
                Err((1, install::again_as_root("BERINGIA_CONFIG,BERINGIA_INSTANCE")))
            } else {
                with_env(|env, _| {
                    Ok(ExitCode::from(
                        install::update::cmd_install(env, &build, zip.as_deref(), json) as u8,
                    ))
                })
            }
        }
        #[cfg(unix)]
        Command::Disk { command } => match command {
            DiskCommand::Copy { run_id } => with_env(|env, sys| {
                println!("{}", run::disk::copy(env, sys, &run_id)?);
                Ok(ExitCode::SUCCESS)
            }),
            #[cfg(unix)]
            DiskCommand::Reset { yes } => with_env(|env, sys| {
                if yes && run::disk::reset_needs_root(run::disk::system_owner(env), install::euid()) {
                    // the legacy disk is root's: as a user's start and stop do
                    return Err(install::again_as_root(
                        "BERINGIA_CONFIG,BERINGIA_INSTANCE,BERINGIA_WIN_CLI",
                    ));
                }
                Ok(match run::disk::reset(env, sys, yes) {
                    Ok(said) => {
                        println!("{said}");
                        ExitCode::SUCCESS
                    }
                    Err((code, e)) => {
                        eprintln!("error: {e}");
                        ExitCode::from(code)
                    }
                })
            }),
            DiskCommand::Create {
                dir,
                size,
                fixed,
                name,
                json,
            } => {
                if install::euid() != 0 {
                    Err((
                        1,
                        install::again_as_root("BERINGIA_CONFIG,BERINGIA_ASSETS,BERINGIA_WIN_CLI,PATH"),
                    ))
                } else {
                    with_env(|env, _| {
                        Ok(ExitCode::from(
                            install::user_disk::cmd_create(env, dir.as_deref(), size, fixed, &name, json) as u8,
                        ))
                    })
                }
            }
            DiskCommand::MigrateVhdx {
                dir,
                size,
                fixed,
                keep_img,
                name,
                json,
            } => {
                if install::euid() != 0 {
                    Err((
                        1,
                        install::again_as_root("BERINGIA_CONFIG,BERINGIA_ASSETS,BERINGIA_WIN_CLI,PATH"),
                    ))
                } else {
                    with_env(|env, sys| {
                        Ok(ExitCode::from(install::user_disk::cmd_migrate_vhdx(
                            env,
                            sys,
                            dir.as_deref(),
                            size,
                            fixed,
                            keep_img,
                            &name,
                            json,
                        ) as u8))
                    })
                }
            }
            DiskCommand::Attach { run_id } => with_env(|env, sys| {
                println!("{}", run::disk::attach(env, sys, &run_id)?);
                Ok(ExitCode::SUCCESS)
            }),
            DiskCommand::Find { uuid } => Ok(ExitCode::from(install::user_disk::cmd_find(&uuid) as u8)),
            DiskCommand::Status { json } => {
                with_env(|env, _| Ok(ExitCode::from(install::user_disk::cmd_status(env, json) as u8)))
            }
            DiskCommand::Init { device, size } => {
                with_env(|env, _| Ok(ExitCode::from(install::user_disk::cmd_init(env, &device, size) as u8)))
            }
            DiskCommand::Grow => Ok(ExitCode::from(install::user_disk::cmd_grow() as u8)),
        },
        #[cfg(unix)]
        Command::Experiment { options } => match run::experiment::parse(&options) {
            Ok(o) => with_env(|env, sys| run::experiment::experiment(env, sys, &o).map(|()| ExitCode::SUCCESS)),
            Err(e) => Err((2, format!("experiment: {e}"))),
        },
        #[cfg(unix)]
        Command::Demo {
            command: DemoCommand::Chrome { args },
        } => with_env(|env, sys| run::demo::run_chrome(env, sys, &args).map(|()| ExitCode::SUCCESS)),
        Command::Perf { args } => match args.split_first() {
            Some((tool, rest)) if tool != "-h" && tool != "--help" => {
                let code = beringia_perf::main(tool, rest, &mut std::io::stdout().lock(), &mut std::io::stderr());
                Ok(ExitCode::from(u8::try_from(code).unwrap_or(1)))
            }
            _ => {
                print!("usage: beringia perf TOOL [ARGS]\n{}", beringia_perf::usage());
                Ok(ExitCode::SUCCESS)
            }
        },
        #[cfg(unix)]
        Command::Input { args } => Ok(run_input(&args, cli.instance)),
        Command::Check { args } => match args.split_first() {
            Some((tool, rest)) if tool != "-h" && tool != "--help" => {
                let code = beringia_checks::main(tool, rest, &mut std::io::stdout().lock(), &mut std::io::stderr());
                Ok(ExitCode::from(u8::try_from(code).unwrap_or(1)))
            }
            _ => {
                print!("usage: beringia check TOOL [ARGS]\n{}", beringia_checks::usage());
                Ok(ExitCode::SUCCESS)
            }
        },
        #[cfg(unix)]
        Command::Debug {
            command: DebugCommand::BootVisual { runner, seconds },
        } => with_env(|env, _| debug::boot_visual(env, &runner, seconds)),
        #[cfg(unix)]
        Command::Debug {
            command: DebugCommand::Harvest { clear, image, outdir },
        } => with_env(|env, sys| {
            run::harvest::harvest(env, sys, clear, image.as_deref(), outdir.as_deref()).map(|()| ExitCode::SUCCESS)
        }),
        #[cfg(unix)]
        Command::Debug {
            command: DebugCommand::Logarchive { what },
        } => match what {
            LogarchiveCommand::Store {
                logarchive,
                store,
                apply,
            } => beringia_runs::logarchive::store(Path::new(&logarchive), Path::new(&store), apply, None)
                .map(|s| {
                    println!("{}", s.line());
                    for f in &s.failures {
                        eprintln!("FAIL {f}");
                    }
                    if s.failures.is_empty() {
                        ExitCode::SUCCESS
                    } else {
                        ExitCode::from(1)
                    }
                })
                .map_err(|m| (1, format!("error: {m}"))),
            LogarchiveCommand::Assemble { logarchive, out, store } => {
                beringia_runs::logarchive::assemble(Path::new(&logarchive), Path::new(&out), Path::new(&store))
                    .map(|n| {
                        println!("assembled {n} files");
                        ExitCode::SUCCESS
                    })
                    .map_err(|m| (1, format!("error: {m}")))
            }
        },
        #[cfg(unix)]
        Command::Debug {
            command:
                DebugCommand::Fbshot {
                    instance: asked,
                    series,
                    every,
                    out,
                },
        } => debug::fbshot(&run::sys::Sys::from_env(), asked, series, every, &out).map_err(|m| (1, m)),
        #[cfg(unix)]
        Command::Debug { command } => Ok(debug_tool(command)),
        #[cfg(unix)]
        Command::Selftest {
            seconds,
            cpus,
            spin,
            instances,
        } => with_env(|env, sys| {
            run::selftest::selftest(env, sys, seconds, cpus, spin, instances).map(|ok| {
                if ok {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::from(1)
                }
            })
        }),
        #[cfg(unix)]
        Command::ConsoleCheck {
            run_dir,
            run_id,
            prefix,
        } => {
            let prefix = prefix
                .or_else(|| std::env::var("BERINGIA_LOG_PREFIX").ok().filter(|p| !p.is_empty()))
                .unwrap_or_else(|| "beringia0:".into());
            let (line, code) = run::console_check::run(&run_dir, &run_id, &prefix);
            println!("{line}");
            Ok(ExitCode::from(code))
        }
        Command::Config { file, command } => settings::config(file.as_deref(), command),
        #[cfg(unix)]
        Command::Xnu { command } => {
            use crate::install::xnu;
            match command {
                XnuCommand::Prepare { check } => with_env(|env, _| xnu::prepare(env, check)),
                XnuCommand::Fakeroot => with_env(|env, _| xnu::fakeroot(env)),
                XnuCommand::Build { target } => with_env(|env, _| xnu::build(env, target)),
                XnuCommand::Export => with_env(|env, _| xnu::export(env)),
                XnuCommand::VmSanitizeCheck { files } => {
                    let prog = std::env::args().next().unwrap_or_default();
                    Ok(crate::darwin::vm_sanitize::main(
                        &format!("{prog} xnu vm-sanitize-check"),
                        &files,
                    ))
                }
            }
        }
        #[cfg(unix)]
        Command::Toolchain {
            command: ToolchainCommand::Setup { steps },
        } => with_env(|env, _| crate::install::toolchain::setup(env, steps)),
        #[cfg(unix)]
        Command::Kc { command } => {
            use crate::install::kc;
            match command {
                KcCommand::Build { closure, kexts } => with_env(|env, _| kc::build(env, closure, kexts)),
                KcCommand::Full { no_kexts, from_system } => {
                    with_env(|env, _| kc::full(env, no_kexts, from_system.as_deref()))
                }
                KcCommand::OtaReconcile {
                    build,
                    from_system,
                    root_hash,
                } => with_env(|env, _| kc::ota_reconcile(env, &build, &from_system, root_hash.as_deref())),
                KcCommand::Kpibind {
                    strict,
                    allow,
                    kext,
                    info_plist,
                    extensions,
                    out,
                } => kc::kpibind_cmd(strict, &allow, &kext, &info_plist, &extensions, &out).map_err(|e| (1, e)),
                KcCommand::Deps { extensions, bundle_ids } => {
                    kc::deps_cmd(&extensions, &bundle_ids).map_err(|e| (1, e))
                }
                KcCommand::Skeleton { kernel, kpi_dir, out } => {
                    kc::skeleton_cmd(&kernel, &kpi_dir, &out).map_err(|e| (1, e))
                }
            }
        }
        Command::Image { command } => match command {
            #[cfg(unix)]
            ImageCommand::Mount { opt, unmount, paths } => with_env(|env, sys| {
                match (unmount, paths.as_slice()) {
                    (true, [m]) => run::mount::unmount(sys, m),
                    (false, [img, m]) => run::mount::mount(env, sys, &opt, img, m),
                    _ => Err("usage: beringia image mount [-o ro|readwrite] IMAGE MOUNTPOINT, or -u MOUNTPOINT".into()),
                }
                .map(|()| ExitCode::SUCCESS)
            }),
            ImageCommand::Manifest { command } => match command {
                ManifestCommand::List { file } => manifest_list(&file).map_err(|message| (1, message)),
            },
            #[cfg(unix)]
            ImageCommand::Audit {
                manifest,
                json,
                xattrs,
                ignore,
                root,
            } => audit(&manifest, json.as_deref(), xattrs, &ignore, &root).map_err(|message| (2, message)),
            #[cfg(unix)]
            ImageCommand::Extract {
                xattr_prefix,
                owners,
                flags,
                subtree,
                payload,
                root,
            } => {
                let subtree = subtree.map(|s| s.trim_matches('/').as_bytes().to_vec());
                extract(&payload, &root, xattr_prefix, owners, subtree, flags.as_deref())
                    .map_err(|message| (1, message))
            }
            ImageCommand::Cryptex1 {
                firmware,
                restored,
                out,
            } => cryptex1(&firmware, &restored, &out).map_err(|message| (1, message)),
            #[cfg(unix)]
            ImageCommand::PkgExpand { pkg, member, out } => match beringia_image::pkg::expand(&pkg, &member, &out) {
                Ok((files, bytes)) => {
                    println!("{files} files, {bytes} bytes into {}", out.display());
                    Ok(ExitCode::SUCCESS)
                }
                Err(e) => Err((1, format!("{}: {e}", pkg.display()))),
            },
            ImageCommand::DyldCache { patch, out } => dyld_cache(&patch, &out).map_err(|message| (1, message)),
            ImageCommand::Volumes {
                json,
                require,
                at,
                boot_group,
                image,
            } => image_volumes(json, require, at, boot_group, &image).map_err(|message| (1, message)),
            #[cfg(unix)]
            ImageCommand::Patch { command } => image_patch(command).map_err(|message| (1, message)),
            #[cfg(unix)]
            ImageCommand::Warm { cold, out } => {
                let a = crate::install::warm::Args { cold, out };
                with_env(|env, sys| crate::install::warm::run(&a, env, sys))
            }
            #[cfg(unix)]
            ImageCommand::Prepare { cold, out } => {
                with_env(|env, sys| crate::install::prepare::run(&cold, &out, env, sys))
            }
            #[cfg(unix)]
            ImageCommand::Cryptexes { assets } => with_env(|env, sys| crate::install::cryptexes::run(assets, env, sys)),
            #[cfg(unix)]
            ImageCommand::Reseal {
                disk,
                assets,
                no_backup,
                json,
            } => {
                if install::euid() != 0 {
                    Err((
                        1,
                        install::again_as_root("BERINGIA_CONFIG,BERINGIA_ASSETS,BERINGIA_INSTANCE"),
                    ))
                } else {
                    with_env(|env, sys| crate::install::reseal::cmd_reseal(disk, assets, no_backup, json, env, sys))
                }
            }
            #[cfg(unix)]
            ImageCommand::Build {
                size,
                bootstrap,
                update,
                payload,
                cryptex1,
                out,
            } => {
                use beringia_image::build::Kind;
                let kind = if bootstrap {
                    Kind::Bootstrap
                } else if update {
                    Kind::Update
                } else {
                    Kind::Image
                };
                let a = crate::install::image_build::Args {
                    size,
                    kind,
                    payload,
                    cryptex1,
                    out,
                };
                with_env(|env, sys| crate::install::image_build::run(&a, env, sys))
            }
            #[cfg(unix)]
            ImageCommand::InodeFlags {
                from,
                dirs,
                image,
                volume,
            } => image_inode_flags(from, dirs, &image, volume).map_err(|message| (1, message)),
            #[cfg(unix)]
            ImageCommand::XattrFlags {
                image,
                volume,
                name,
                flags,
            } => parse_flags(&flags)
                .and_then(|f| u16::try_from(f).map_err(|_| format!("{flags}: not a 16-bit flags word")))
                .and_then(|f| beringia_image::apfs_write::xattr_flags(&image, volume, &name, f))
                .map(|said| {
                    println!("{said}");
                    ExitCode::SUCCESS
                })
                .map_err(|message| (1, message)),
            ImageCommand::Firmlinks { payload } => std::fs::read(&payload)
                .map_err(|e| (1, format!("{}: {e}", payload.display())))
                .and_then(|data| {
                    let found = beringia_image::apfs_write::firmlink_paths(&data);
                    if found.is_empty() {
                        return Err((1, format!("no path in {}", payload.display())));
                    }
                    println!("{}", found.join("\n"));
                    Ok(ExitCode::SUCCESS)
                }),
        },
    };
    match done {
        Ok(code) => code,
        Err((code, message)) => {
            if message.starts_with("error: ") || message.starts_with("beringia config: ") {
                eprintln!("{message}");
            } else {
                eprintln!("beringia: {message}");
            }
            ExitCode::from(code)
        }
    }
}

/// `beringia image volumes`: the container's volumes, or whether it has the roles asked for, or its boot group.
fn image_volumes(
    json: bool,
    require: Option<Vec<String>>,
    at: Option<Vec<String>>,
    boot_group: bool,
    image: &std::path::Path,
) -> Result<ExitCode, String> {
    use beringia_image::apfs;
    let name = image.display();
    let c = apfs::read(image).map_err(|e| format!("{name}: {e}"))?;
    if let Some(roles) = require {
        let missing = apfs::missing_roles(&c.volumes, &roles);
        if !missing.is_empty() {
            return Err(format!(
                "{name}: no {} volume (its volumes: {})",
                missing.join(", "),
                apfs::names_and_roles(&c.volumes)
            ));
        }
    } else if let Some(roles) = at {
        if let Some(why) = apfs::roles_at(&c.volumes, &roles) {
            return Err(format!("{name}: {why}"));
        }
    } else if boot_group {
        println!(
            "{}",
            apfs::boot_group(&c.volumes).map_err(|why| format!("{name}: {why}"))?
        );
    } else if json {
        println!("{}", serde_json::to_string_pretty(&c).map_err(|e| e.to_string())?);
    } else {
        print!("{}", apfs::listing(&c));
    }
    Ok(ExitCode::SUCCESS)
}

/// A flags word: 0x hex or decimal.
#[cfg(unix)]
fn parse_flags(s: &str) -> Result<u64, String> {
    match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(h) => u64::from_str_radix(h, 16),
        None => s.parse(),
    }
    .map_err(|_| format!("{s}: not a number"))
}

/// `beringia image inode-flags`.
#[cfg(unix)]
fn image_inode_flags(
    from: Option<PathBuf>,
    dirs: Option<String>,
    image: &std::path::Path,
    volume: usize,
) -> Result<ExitCode, String> {
    use beringia_image::apfs_write;
    let said = match (from, dirs) {
        (Some(list), _) => {
            let text = std::fs::read_to_string(&list).map_err(|e| format!("{}: {e}", list.display()))?;
            apfs_write::inode_flags_from(image, volume, &apfs_write::parse_flag_list(&text)?)?
        }
        (None, Some(f)) => apfs_write::dirs_internal_flags(image, volume, parse_flags(&f)?)?,
        (None, None) => return Err("--from LIST or --dirs FLAGS".into()),
    };
    println!("{said}");
    Ok(ExitCode::SUCCESS)
}

/// `beringia image patch`: one change to a mounted image, written root:wheel; what it did, as one line.
#[cfg(unix)]
fn image_patch(command: PatchCommand) -> Result<ExitCode, String> {
    use beringia_image::{account, jobs, patch, settings as image_settings};
    use std::path::Path;
    let said = match command {
        PatchCommand::CopyInto { src, dest, mount } => patch::copy_into(&src, &dest, &mount, patch::ROOT)?,
        PatchCommand::ChanDaemon { user, program, mount } => {
            let user = match user {
                Some(u) => u,
                None => patch::session_user(account::find(&mount)?),
            };
            patch::chan_daemon(&program, &mount, &user, patch::ROOT)?
        }
        PatchCommand::DisplaysAgent { user, program, mount } => {
            let account = match user {
                Some(u) => Some((u, patch::ACCOUNT)),
                None => account::find(&mount)?,
            };
            patch::displays_agent(&program, &mount, patch::ROOT, account)?
        }
        PatchCommand::TccGrant {
            user,
            service,
            client,
            mount,
        } => {
            if user {
                patch::tcc_grant_user(&mount, &service, &client, "beringia", patch::ACCOUNT)?
            } else {
                patch::tcc_grant(&mount, &service, &client)?
            }
        }
        PatchCommand::ProbeDaemon { words } => jobs::probe_daemon(&jobs::Probe::parse(&words)?, patch::ROOT)?.1,
        PatchCommand::FsMount {
            user,
            if_account,
            program,
            words,
        } => {
            let (mount, drives) = words.split_last().ok_or("no mount point")?;
            let found = account::find(Path::new(mount))?;
            if if_account && user.is_none() && found.is_none() {
                "fs-mount: skipped (no account in image yet; will mount after Setup Assistant)".to_string()
            } else {
                let user = match user {
                    Some(u) => u,
                    None => patch::folders_user(None, found)?,
                };
                jobs::fs_mount(&program, drives, Path::new(mount), &user, patch::ROOT)?
            }
        }
        PatchCommand::WindowsShare {
            user,
            script,
            conf,
            mount,
        } => {
            let script = script.unwrap_or_else(|| settings::repo_root().join("tools/net/share-mount.sh"));
            let user = match user {
                Some(u) => u,
                None => patch::folders_user(None, account::find(&mount)?)?,
            };
            jobs::windows_share(&conf, &script, &mount, &user, patch::ROOT, None)?
        }
        PatchCommand::LaunchdDisabled {
            undo,
            enable,
            user,
            words,
        } => {
            let (mount, labels) = words.split_last().ok_or("no mount point")?;
            let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
            let value = if undo { None } else { Some(!enable) };
            let d = image_settings::launchd_disabled(Path::new(mount), &labels, value, user, patch::ROOT)?;
            image_settings::overrides_summary(Path::new(mount), user, &d)
        }
        PatchCommand::HostedSettings { mount } => {
            let icons = std::env::var("BERINGIA_DISABLE_ICONSERVICES").as_deref() == Ok("1");
            image_settings::hosted_settings(&mount, icons, patch::ROOT)?
        }
        PatchCommand::GuiUser { words } => {
            let (mount, rest) = words.split_last().ok_or("no mount point")?;
            let a = match rest {
                [] => account::DEFAULT,
                [name, password, uid] => account::Account {
                    name,
                    password,
                    uid: uid.parse().map_err(|_| format!("bad uid {uid:?}"))?,
                },
                _ => return Err("usage: beringia image patch gui-user [NAME PASSWORD UID] MNT".into()),
            };
            let system = account::system_root_from_env();
            account::gui_user(Path::new(mount), system.as_deref(), &a, account::Owners::image(a.uid))?
        }
        PatchCommand::RemoteLogin {
            key,
            allow_passwords,
            user,
            mount,
        } => image_settings::remote_login(&mount, key.as_deref(), allow_passwords, &user, patch::ROOT, None)?,
        PatchCommand::GuestAgent {
            user,
            drives,
            trim,
            tz,
            program,
            mount,
        } => {
            let found = account::find(&mount)?;
            let account = match &user {
                Some(u) => Some((u.clone(), patch::ACCOUNT)),
                None => found.clone(),
            };
            let session_user = match user {
                Some(u) => u,
                None => patch::session_user(found),
            };
            let drive_list: Vec<String> = drives
                .unwrap_or_default()
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect();
            patch::guest_agent(
                &program,
                &mount,
                &session_user,
                &drive_list,
                trim,
                tz.as_deref(),
                patch::ROOT,
                account,
            )?
        }
    };
    println!("{said}");
    Ok(ExitCode::SUCCESS)
}

/// The instance: -i, else BERINGIA_INSTANCE, else 0.
#[cfg(unix)]
/// `beringia debug TOOL`: the developer tools that read dumps, logs and screenshots, each with its stdout, stderr and
/// exit status.
#[cfg(unix)]
fn debug_tool(command: DebugCommand) -> ExitCode {
    use std::io::Read;
    let (mut out, mut err) = (io::stdout().lock(), io::stderr());
    let stdin = || {
        let mut b = Vec::new();
        let _ = io::stdin().read_to_end(&mut b);
        b
    };
    let code = match command {
        DebugCommand::Dyldsym { cache, slide, addr } => {
            debug::dyldsym::main(&cache, slide, &addr, &mut { stdin }, &mut out, &mut err)
        }
        DebugCommand::FlushTrace { file } => debug::flush_trace::main(&file, &mut out, &mut err),
        DebugCommand::Peek2bin { args } => debug::peek2bin::main(&args, &stdin(), &mut out, &mut err),
        DebugCommand::ShotsToPng(ShotsToPngCommand::Bmp { dirs, apply, manifest }) => {
            let manifest = manifest.filter(|m| !m.is_empty());
            beringia_shots::migrate::bmp_main(&dirs, apply, manifest.as_deref().map(Path::new), &mut out, &mut err)
        }
        DebugCommand::ShotsToPng(ShotsToPngCommand::Raw {
            dirs,
            apply,
            stop_after_io_errors,
        }) => beringia_shots::migrate::raw_main(&dirs, apply, stop_after_io_errors, &mut out, &mut err),
        DebugCommand::ShotsToPng(ShotsToPngCommand::VerifyBmpManifest { root, manifest }) => {
            beringia_shots::migrate::verify_main(&root, &manifest, &mut out, &mut err)
        }
        #[cfg(target_os = "linux")]
        DebugCommand::Snap2png { args } => beringia_gpud::snap::main(&args, &mut out, &mut err),
        DebugCommand::StressSummary { args } => debug::stress_summary::main(&args, &mut out, &mut err),
        DebugCommand::Symbolize { kernel, slide, nm } => {
            debug::symbolize::main(&kernel, slide, nm.as_deref(), &stdin(), &mut out, &mut err)
        }
        #[cfg(target_os = "linux")]
        DebugCommand::TraceSummary { args } => beringia_gpud::trace_summary::main(&args, &mut out, &mut err),
        DebugCommand::UserReturnCheck { args } => debug::user_return::main(&args, &mut out, &mut err),
        DebugCommand::VailProbe { log } => debug::vail_probe::main(&log, &mut out, &mut err),
        DebugCommand::Harvest { .. }
        | DebugCommand::Logarchive { .. }
        | DebugCommand::BootVisual { .. }
        | DebugCommand::Fbshot { .. } => unreachable!("matched before"),
    };
    let _ = out.flush();
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}

/// `beringia input`, with the instance `beringia -i N` gave before it.
#[cfg(unix)]
fn run_input(args: &[String], instance: Option<u32>) -> ExitCode {
    let sys = run::sys::Sys::from_env();
    let code = crate::input::main(&sys, args, instance, &mut io::stdout().lock(), &mut io::stderr());
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}

fn instance(asked: Option<u32>) -> u32 {
    asked.unwrap_or_else(|| {
        std::env::var("BERINGIA_INSTANCE")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    })
}

/// A run command with the configuration and the machine: its errors are "error: ..." with exit 1, as the scripts'.
#[cfg(unix)]
fn with_env(
    f: impl FnOnce(&beringia_core::Env, &run::sys::Sys) -> Result<ExitCode, String>,
) -> Result<ExitCode, (u8, String)> {
    let env = beringia_core::Env::load(&settings::repo_root()).map_err(|e| (1, format!("error: {e}")))?;
    let sys = run::sys::Sys::from_env();
    f(&env, &sys).map_err(|e| (1, format!("error: {e}")))
}

/// Writes to standard output until the reader has what it wanted (`| head`): that is not an error.
struct Out(BufWriter<io::StdoutLock<'static>>, bool);

impl Out {
    fn new() -> Self {
        Out(BufWriter::new(io::stdout().lock()), false)
    }

    fn line(&mut self, line: &[u8]) -> Result<(), String> {
        if !self.1 {
            match self.0.write_all(line).and_then(|()| self.0.write_all(b"\n")) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::BrokenPipe => self.1 = true,
                Err(e) => return Err(format!("writing to standard output: {e}")),
            }
        }
        Ok(())
    }

    fn finish(mut self) -> Result<(), String> {
        match self.0.flush() {
            Err(e) if !self.1 && e.kind() != io::ErrorKind::BrokenPipe => {
                Err(format!("writing to standard output: {e}"))
            }
            _ => Ok(()),
        }
    }
}

/// What the removed `tools/disk/mtree.py list` prints for the same manifest: `type inode path`, `?` and `-` for what an entry
/// does not say, `.` for the root.
fn cryptex1(firmware: &Path, restored: &Path, out: &Path) -> Result<ExitCode, String> {
    let files = beringia_image::cryptex::cryptex1_files(firmware, restored)?;
    std::fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let mut o = Out::new();
    for (src, name) in files {
        std::fs::copy(&src, out.join(&name)).map_err(|e| format!("{} -> {name}: {e}", src.display()))?;
        o.line(format!("{name} {}", src.display()).as_bytes())?;
    }
    o.finish()?;
    Ok(ExitCode::SUCCESS)
}

fn dyld_cache(patch: &Path, out: &Path) -> Result<ExitCode, String> {
    let mut o = Out::new();
    for (path, size) in beringia_image::cryptex::dyld_caches(patch, out)? {
        o.line(format!("{size} {path}").as_bytes())?;
    }
    o.finish()?;
    Ok(ExitCode::SUCCESS)
}

fn manifest_list(file: &Path) -> Result<ExitCode, String> {
    let bytes = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let records = manifest::records(&bytes).map_err(|e| format!("{}: {e}", file.display()))?;
    let mut out = Out::new();
    let mut line = Vec::new();
    for record in records {
        let record = record.map_err(|e| format!("{}: {e}", file.display()))?;
        line.clear();
        line.extend_from_slice(record.kind.as_ref().map_or("?", |kind| kind.name()).as_bytes());
        line.push(b' ');
        line.extend_from_slice(
            record
                .inode
                .map_or("-".to_string(), |inode| inode.to_string())
                .as_bytes(),
        );
        line.push(b' ');
        line.extend_from_slice(if record.path.is_empty() { b"." } else { &record.path });
        out.line(&line)?;
        if out.1 {
            break;
        }
    }
    out.finish()?;
    Ok(ExitCode::SUCCESS)
}

#[cfg(unix)]
fn audit(
    manifest_file: &Path,
    json: Option<&Path>,
    xattrs: bool,
    ignore: &[String],
    root: &Path,
) -> Result<ExitCode, String> {
    use beringia_image::audit::{compare, Finding, Options, What};
    use std::collections::BTreeMap;

    let bytes = std::fs::read(manifest_file).map_err(|e| format!("{}: {e}", manifest_file.display()))?;
    let records = manifest::records(&bytes).map_err(|e| format!("{}: {e}", manifest_file.display()))?;
    let options = Options {
        xattrs,
        ignore: ignore
            .iter()
            .map(|path| path.trim_matches('/').as_bytes().to_vec())
            .collect(),
    };
    let report = compare(records, root, &options).map_err(|e| e.to_string())?;
    if let Some(json) = json {
        let file = std::fs::File::create(json).map_err(|e| format!("{}: {e}", json.display()))?;
        let mut file = BufWriter::new(file);
        serde_json::to_writer_pretty(&mut file, &report)
            .map_err(io::Error::from)
            .and_then(|()| file.write_all(b"\n"))
            .and_then(|()| file.flush())
            .map_err(|e| format!("{}: {e}", json.display()))?;
    }

    let count = |findings: &[Finding], of: &dyn Fn(&Finding) -> String| {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for finding in findings {
            *counts.entry(of(finding)).or_default() += 1;
        }
        counts
    };
    let listed = |counts: &BTreeMap<String, usize>| {
        let parts: Vec<String> = counts.iter().map(|(name, n)| format!("{name} {n}")).collect();
        if parts.is_empty() {
            String::new()
        } else {
            format!(" ({})", parts.join(", "))
        }
    };
    let what = |finding: &Finding| {
        match finding.what {
            What::Missing => "missing",
            What::Extra => "extra",
            What::Type => "type",
            What::Links => "links",
            What::Xattrs => "xattrs",
            What::Unreadable => "unreadable",
        }
        .to_string()
    };
    // the first three directories of a path say where a group of findings is
    let top = |finding: &Finding| {
        let path = String::from_utf8_lossy(&finding.path);
        path.split('/').take(3).collect::<Vec<_>>().join("/")
    };
    let mut out = Out::new();
    out.line(format!("manifest entries: {}; here: {}", report.entries, report.present).as_bytes())?;
    let kinds = count(&report.missing, &|finding| finding.expected.clone());
    out.line(format!("missing: {}{}", report.missing.len(), listed(&kinds)).as_bytes())?;
    let kinds = count(&report.extra, &|finding| {
        finding
            .found
            .split(' ')
            .next()
            .unwrap_or("")
            .trim_end_matches(',')
            .to_string()
    });
    out.line(format!("extra: {}{}", report.extra.len(), listed(&kinds)).as_bytes())?;
    out.line(
        format!(
            "differing: {}{}",
            report.differing.len(),
            listed(&count(&report.differing, &what))
        )
        .as_bytes(),
    )?;
    for (title, findings) in [
        ("missing", &report.missing),
        ("extra", &report.extra),
        ("differing", &report.differing),
    ] {
        if findings.is_empty() {
            continue;
        }
        out.line(format!("{title}, by top directories:").as_bytes())?;
        let mut tops: Vec<(String, usize)> = count(findings, &top).into_iter().collect();
        tops.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        for (dir, n) in tops.iter().take(25) {
            out.line(format!("  {n:7}  {}", if dir.is_empty() { "." } else { dir }).as_bytes())?;
        }
        if tops.len() > 25 {
            out.line(format!("  and {} more", tops.len() - 25).as_bytes())?;
        }
    }
    out.finish()?;
    Ok(if report.is_clean() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

#[cfg(unix)]
fn extract(
    payload: &Path,
    root: &Path,
    xattr_prefix: String,
    owners: bool,
    subtree: Option<Vec<u8>>,
    flags: Option<&Path>,
) -> Result<ExitCode, String> {
    use beringia_image::extract;

    let options = extract::Options {
        xattr_prefix,
        owners,
        subtree,
    };
    let written = extract::extract_path(payload, root, &options)?;
    if let Some(flags) = flags {
        let mut text = String::new();
        for (inode, value) in &written.flags {
            text.push_str(&format!("{inode} {value:#010x}\n"));
        }
        std::fs::write(flags, text).map_err(|e| format!("{}: {e}", flags.display()))?;
    }
    let mut out = Out::new();
    out.line(
        format!(
            "{} directories, {} files, {} symlinks, {} links, {} bytes; {} inodes with BSD flags",
            written.dirs,
            written.files,
            written.symlinks,
            written.links,
            written.bytes,
            written.flags.len()
        )
        .as_bytes(),
    )?;
    out.finish()?;
    Ok(ExitCode::SUCCESS)
}
