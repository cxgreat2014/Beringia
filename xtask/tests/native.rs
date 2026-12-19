// SPDX-License-Identifier: GPL-2.0-only
//! The native code and the patches, as far as Linux without macOS, a kernel tree or XNU can check them: the C that
//! compiles in user space, built with the system's cc and run (xtask/tests/c/), and the sources and patches read as
//! text. Moved from tests/tools/: test_capture_start.py, test_disk_io.py, test_audio_host.py, test_audio_hal.py,
//! test_audio_kext.py, test_metal_switch.py, test_metal_device_selectors.py, test_work_interval.py and
//! test_stackshot.py, one module each.
//!
//! The text checks are ported as text: what they protect is a line of a patch that XNU's build applies, or of kernel,
//! kext and plug-in code that only a boot runs (the property each names: a call that must not sleep, a call made only
//! between two others, a selector overridden).
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use regex::Regex;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").canonicalize().unwrap()
}

fn read(rel: &str) -> String {
    fs::read_to_string(repo().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

/// The body of the C or shell function whose first line starts with `head`, up to its closing "\n}\n".
fn body<'a>(text: &'a str, head: &str) -> &'a str {
    let start = text.find(head).unwrap_or_else(|| panic!("no {head}"));
    let end = start + text[start..].find("\n}\n").expect("the function's end");
    &text[start..end]
}

fn count(text: &str, needle: &str) -> usize {
    text.matches(needle).count()
}

/// The patches of patches/xnu/series, comments and blank lines left out.
fn series() -> Vec<String> {
    read("patches/xnu/series")
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(String::from)
        .collect()
}

/// Build xtask/tests/c/`harness` (with `sources` of the repository, `include` on the path) with the system's cc
/// and run it: its stdout, and whether it succeeded.
fn build_and_run(name: &str, harness: &str, include: &str, sources: &[&str], flags: &[&str]) -> (bool, String) {
    let dir = std::env::temp_dir().join(format!("xtask-native-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let exe = dir.join(name);
    let mut cc = Command::new("cc");
    cc.args(flags).arg("-I").arg(repo().join(include));
    for s in sources {
        cc.arg(repo().join(s));
    }
    cc.arg(repo().join("xtask/tests/c").join(harness))
        .arg("-o")
        .arg(&exe)
        .arg("-lm");
    let built = cc.output().expect("cc: the C tests need the system's compiler");
    assert!(built.status.success(), "cc: {}", String::from_utf8_lossy(&built.stderr));
    let out = Command::new(&exe).output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned())
}

/// A plist's dictionary.
fn plist(rel: &str) -> plist::Dictionary {
    plist::Value::from_file(repo().join(rel))
        .unwrap()
        .into_dictionary()
        .unwrap()
}

/// The capture-start retry state machine (tools/macos/capture-start.c), built and run on Linux: a TIMEOUT is retried,
/// an OK or an ERROR stops at once, attempts < 1 still attempts once.
mod capture_start {
    use super::*;

    #[test]
    fn retries_timeouts_only() {
        let (ok, out) = build_and_run(
            "capture_start_test",
            "capture_start_test.c",
            "tools/macos",
            &["tools/macos/capture-start.c"],
            &["-std=c99", "-Wall", "-Wextra", "-Werror"],
        );
        assert!(ok, "{out}");
        for case in ["ok 1 timeout", "ok 2 timeout", "ok 3 error", "ok 4 zero"] {
            assert!(out.contains(case), "{out}");
        }
    }
}

/// The guest's disk is read and written past Linux's page cache.
///
/// macOS keeps its own cache of what it reads. Until 2026-12-12 Linux kept two more copies of the same blocks: the
/// loader read the snapshot device through the page cache, and the snapshot's origin was a loop device that read the
/// golden image through the page cache again (7 to 14 GiB of the host's memory in one boot). Now the host module opens
/// the disk with O_DIRECT and moves the data through one buffer of its own, and both loop devices are set to direct
/// I/O.
mod disk_io {
    use super::*;

    #[test]
    fn gather_skip_and_scatter_cross_segment_ends() {
        let (ok, out) = build_and_run(
            "walk",
            "diskio_walk.c",
            "native/linux/host",
            &[],
            &["-Wall", "-Werror", "-O1"],
        );
        assert!(ok);
        assert_eq!(
            out.lines().collect::<Vec<_>>(),
            [
                "gather 8: 0 1 2 3 4 5 6 7",
                "skip 8 -> seg 3 at 2",
                "gather 5: 8 9 10 11 12 -> seg 4",
                "scatter 13: 100 101 102 103 104 | 105 | 106 107 108 109 110 111 112 -> seg 4",
            ]
        );
    }

    #[test]
    fn the_host_opens_the_disk_with_o_direct() {
        assert!(body(&read("native/linux/host/main.c"), "void *bh_disk_open(").contains("O_DIRECT"));
    }

    #[test]
    fn the_loader_uses_the_disk_calls_for_the_guest_disk() {
        for rel in ["native/linux/loader/hostcalls.c", "native/linux/loader/main.c"] {
            for line in read(rel).lines() {
                assert!(
                    !(line.contains("disk_file") && line.contains("bh_file_")),
                    "{rel}: the guest's disk through the page cache: {}",
                    line.trim()
                );
            }
        }
        assert!(read("native/linux/loader/hostcalls.c").contains("bh_disk_rw(ldr.disk_file"));
        assert!(read("native/linux/loader/main.c").contains("bh_disk_open(disk"));
    }

    /// Text: setting up the loop devices needs root and a disk image.
    #[test]
    fn both_loop_devices_of_a_snapshot_are_set_to_direct_io() {
        let text = read("crates/cli/src/run/disk.rs");
        assert!(text.contains("self.sys.quiet(\"losetup\", [\"--direct-io=on\", dev]);"));
    }

    /// Text: which module loads depends on the machine's kernel.
    #[test]
    fn the_snapshot_target_comes_from_the_kernels_own_modules_first() {
        let text = read("crates/cli/src/run/disk.rs");
        let have = &text[text.find("fn have_dm_snapshot(").unwrap()..];
        assert!(have.find("\"dm_snapshot\"").unwrap() < have.find("BERINGIA_DM_SNAPSHOT_KO").unwrap());
    }
}

/// The sound macOS plays reaches Linux: host call 48 and /dev/beringia-audio (docs/superpowers/plans/
/// 2026-12-12-sound.md). The foreign kernel's end is a host call that never sleeps: with nobody reading, or a reader
/// that fell behind, the bytes are dropped and counted, and macOS goes on playing. The ring's logic is a header that
/// compiles in user space.
mod audio_host {
    use super::*;

    #[test]
    fn bytes_come_out_as_they_went_in_and_a_full_ring_drops_whole_pieces() {
        let (ok, out) = build_and_run(
            "ring",
            "audioring.c",
            "native/linux/host",
            &[],
            &["-Wall", "-Werror", "-O1"],
        );
        assert!(ok);
        assert_eq!(
            out.lines().collect::<Vec<_>>(),
            [
                "ring 262144 frame 8",
                "put 4096 used 4096",
                "get 96 same 1 used 4000", // whole frames only
                "get 4000 same 1 used 0",
                "filled 260000 then put 0 dropped 4096 used 260000",
                "drained 260000 same 1",
                "reset used 0 resets 1 get 0",
                "bytes 264896",
            ]
        );
    }

    #[test]
    fn the_abi_has_the_call_and_one_format() {
        let abi = read("native/include/beringia/abi.h");
        assert!(Regex::new(r"BERINGIA_CALL_AUDIO_WRITE\s*=\s*48,")
            .unwrap()
            .is_match(&abi));
        assert_eq!(Regex::new(r"=\s*48,").unwrap().find_iter(&abi).count(), 1);
        for (name, value) in [("RATE", "48000"), ("CHANNELS", "2"), ("FRAME_BYTES", "8")] {
            let re = Regex::new(&format!(r"#define BERINGIA_AUDIO_{name}\s+{value}\b")).unwrap();
            assert!(re.is_match(&abi), "{name}");
        }
        // the ring's frame is the ABI's
        assert!(Regex::new(r"#define BH_AUDIO_FRAME\s+8\b")
            .unwrap()
            .is_match(&read("native/linux/host/audioring.h")));
    }

    #[test]
    fn the_loader_passes_whole_frames_within_one_page() {
        let text = read("native/linux/loader/hostcalls.c");
        assert!(text.contains("case BERINGIA_CALL_AUDIO_WRITE:"));
        let call = body(&text, "static long ldr_audio(");
        assert!(call.contains("bh_audio_write(NULL, 0)")); // (0, 0): the stream restarts
        assert!(call.contains("% BERINGIA_AUDIO_FRAME_BYTES"));
        assert!(call.contains("(a1 & 4095) + a2 > 4096"));
    }

    #[test]
    fn the_host_call_never_sleeps() {
        let audio = read("native/linux/host/audio.c");
        let write = body(&audio, "long bh_audio_write(");
        for sleeper in [
            "mutex_lock",
            "msleep",
            "wait_event",
            "kernel_write",
            "schedule(",
            "kmalloc",
            "copy_to_user",
        ] {
            assert!(!write.contains(sleeper), "{sleeper}");
        }
        assert!(write.contains("bh_audio_put("));
        assert!(write.contains("spin_lock_irqsave"));
    }

    #[test]
    fn with_nobody_reading_the_bytes_are_taken_and_counted_as_dropped() {
        let audio = read("native/linux/host/audio.c");
        let write = body(&audio, "long bh_audio_write(");
        assert!(
            Regex::new(r"if \(!a->open\) \{\s*a->ring\.dropped \+= len;\s*ret = len;")
                .unwrap()
                .is_match(write)
        );
    }

    #[test]
    fn the_module_has_the_device_for_each_instance() {
        assert!(Regex::new(r"bh-c := .*\baudio\b")
            .unwrap()
            .is_match(&read("native/linux/host/Kbuild")));
        assert!(read("native/linux/host/audio.c").contains("BH_DEV_NAME(\"beringia-audio\")"));
        let main = read("native/linux/host/main.c");
        assert!(main.contains("bh_audio_init()"));
        assert!(main.contains("bh_audio_exit()"));
    }

    #[test]
    fn a_new_reader_starts_with_new_sound() {
        let audio = read("native/linux/host/audio.c");
        let opened = body(&audio, "static int audio_open(");
        assert!(opened.contains("-EBUSY"));
        assert!(opened.contains("bh_audio_reset(&a->ring)"));
    }

    #[test]
    fn the_run_gives_the_device_to_the_trees_owner_and_ends_its_reader() {
        assert!(read("crates/cli/src/run/boot.rs").contains("\"beringia-audio\","));
        assert!(read("native/linux/loader/main.c").contains("bh_audio_hangup();"));
    }
}

/// macOS's sound card, tools/audio/hal (docs/superpowers/plans/2026-12-12-sound.md, Task 4): its arithmetic run on
/// Linux (halcore.h), and what can be checked of the plug-in without macOS.
mod audio_hal {
    use super::*;

    const SRC: &str = "tools/audio/hal/BeringiaAudioPlugIn.c";

    #[test]
    fn volume_mute_and_the_clock() {
        let (ok, out) = build_and_run("hal", "halcore.c", "tools/audio/hal", &[], &["-Wall", "-Werror", "-O1"]);
        assert!(ok);
        assert_eq!(
            out.lines().collect::<Vec<_>>(),
            [
                "gain 0.0000 0.0251 1.0000 0.0000",
                "db -64.0 -32.0 0.0 scalar 0.500 0.000",
                "muted 0 -0 0 0",
                "full 1 -0.5 0.25 1",
                "clock ok 1; after 1 s: sample 32768 host 682667666",
            ]
        );
    }

    #[test]
    fn the_info_plist_makes_it_a_hal_plugin_that_loads_with_the_driver() {
        let p = plist("tools/audio/hal/Info.plist");
        let strings = |v: &plist::Value| -> Vec<String> {
            v.as_array()
                .unwrap()
                .iter()
                .map(|s| s.as_string().unwrap().to_string())
                .collect()
        };
        assert_eq!(
            strings(&p["AudioServerPlugIn_IOKitUserClients"]),
            ["BeringiaAudioUserClient"]
        );
        let cond = p["AudioServerPlugIn_LoadingConditions"].as_dictionary().unwrap();
        assert_eq!(cond.len(), 1);
        let matching = cond["IOService Matching"].as_array().unwrap();
        assert_eq!(matching.len(), 1);
        let m = matching[0].as_dictionary().unwrap();
        assert_eq!(m.len(), 1);
        assert_eq!(m["IOProviderClass"].as_string(), Some("BeringiaAudio"));
        let factories = p["CFPlugInFactories"].as_dictionary().unwrap();
        let values: Vec<&str> = factories.values().map(|v| v.as_string().unwrap()).collect();
        assert_eq!(values, ["BeringiaAudio_Create"]);
        let keys: Vec<String> = factories.keys().cloned().collect();
        let types = p["CFPlugInTypes"].as_dictionary().unwrap();
        assert_eq!(types.len(), 1);
        assert_eq!(strings(&types["443ABAB8-E7B3-491A-B985-BEB9187030DB"]), keys);
        assert!(read(SRC).contains("void *BeringiaAudio_Create("));
        assert_eq!(p["CFBundleExecutable"].as_string(), Some("BeringiaAudio"));
    }

    #[test]
    fn the_user_client_and_its_methods_are_the_kexts() {
        let src = read(SRC);
        let kext = read("native/macos/kexts/BeringiaAudio/BeringiaAudio.cpp");
        assert!(src.contains("IOServiceMatching(\"BeringiaAudio\")"));
        assert!(kext.contains("{ &BeringiaAudioUserClient::methodWrite,"));
        assert!(Regex::new(r"#define METHOD_WRITE\s+0\b").unwrap().is_match(&src));
        assert!(Regex::new(r"#define METHOD_RESET\s+1\b").unwrap().is_match(&src));
        assert!(src.contains("4096"));
    }

    #[test]
    fn the_driver_is_called_only_between_start_and_stop() {
        let src = read(SRC);
        assert!(src.contains("IOConnectCallMethod("));
        for head in [
            "static OSStatus hal_start_io(",
            "static OSStatus hal_stop_io(",
            "static OSStatus hal_do_io(",
        ] {
            assert!(src.contains(head), "{head}");
        }
        let do_io = body(&src, "static OSStatus hal_do_io(");
        assert!(do_io.contains("kAudioServerPlugInIOOperationWriteMix"));
        assert!(do_io.contains("g.connection"));
        assert!(body(&src, "static void driver_close(").contains("g.connection = IO_OBJECT_NULL;"));
    }

    #[test]
    fn the_properties_coreaudio_asks_of_a_device_are_there() {
        // Apple's AudioServerPlugIn.h / AudioHardwareBase.h: the plug-in's box and clock lists, the device's channel
        // layout; run 20261212-181927: CoreAudio refused the device after a property it asked for was missing
        let src = read(SRC);
        for sel in [
            "kAudioPlugInPropertyBoxList",
            "kAudioPlugInPropertyClockDeviceList",
            "kAudioPlugInPropertyTranslateUIDToBox",
            "kAudioDevicePropertyPreferredChannelLayout",
            "kAudioObjectPropertyCustomPropertyInfoList",
            "kAudioDevicePropertyClockAlgorithm",
            "kAudioDevicePropertyConfigurationApplication",
        ] {
            assert!(src.contains(sel), "{sel}");
        }
    }

    #[test]
    fn the_devices_input_streams_are_an_empty_list_not_a_missing_property() {
        let src = read(SRC);
        let empty = body(&src, "static bool empty_list(");
        assert!(empty.contains("a->mScope == kAudioObjectPropertyScopeInput"));
        assert!(empty.contains("kAudioDevicePropertyStreams"));
    }

    #[test]
    fn a_missing_property_is_logged_in_public() {
        let src = read(SRC);
        assert!(src.contains("unknown(\"GetPropertyDataSize\", obj, a);"));
        assert!(src.contains("%{public}s: object %u has no property"));
    }

    #[test]
    fn the_format_is_the_abis() {
        let src = read(SRC);
        assert!(src.contains("#include \"beringia/abi.h\""));
        assert!(src.contains("BERINGIA_AUDIO_RATE"));
        assert!(src.contains("kAudioFormatFlagIsFloat"));
    }
}

/// macOS's sound driver, native/macos/kexts/BeringiaAudio (docs/superpowers/plans/2026-12-12-sound.md, Task 3): what
/// can be checked without building it for macOS. That the kernel collection links it is crates/cli/src/install/kc.rs's
/// test.
mod audio_kext {
    use super::*;

    const KEXT: &str = "native/macos/kexts/BeringiaAudio";

    fn src() -> String {
        read(&format!("{KEXT}/BeringiaAudio.cpp"))
    }

    #[test]
    fn it_is_built_into_the_prelinked_kernel() {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(repo().join(KEXT).join("build.sh"))
            .unwrap()
            .permissions()
            .mode();
        assert_ne!(mode & 0o111, 0, "build.sh is not executable");
        assert!(read("native/macos/kexts/README.md").contains("[BeringiaAudio](BeringiaAudio/README.md)"));
    }

    #[test]
    fn the_personality_names_the_classes_of_the_source() {
        let p = plist(&format!("{KEXT}/Info.plist"));
        let personality = p["IOKitPersonalities"].as_dictionary().unwrap()["BeringiaAudio"]
            .as_dictionary()
            .unwrap()
            .clone();
        assert_eq!(personality["IOClass"].as_string(), Some("BeringiaAudio"));
        assert_eq!(
            personality["IOUserClientClass"].as_string(),
            Some("BeringiaAudioUserClient")
        );
        let src = src();
        assert!(src.contains("OSDefineMetaClassAndStructors(BeringiaAudio, IOService)"));
        assert!(src.contains("OSDefineMetaClassAndStructors(BeringiaAudioUserClient, IOUserClient)"));
    }

    #[test]
    fn the_call_and_the_frame_come_from_the_abi() {
        let src = src();
        assert!(src.contains("BERINGIA_CALL_AUDIO_WRITE"));
        assert!(!Regex::new(r"hostCall\(fHostCall,\s*48\b").unwrap().is_match(&src));
        assert!(body(&src, "IOReturn BeringiaAudioUserClient::methodWrite(")
            .contains("length % BERINGIA_AUDIO_FRAME_BYTES"));
    }

    #[test]
    fn a_write_is_bounded_by_the_page_and_takes_no_descriptor() {
        let src = src();
        let write = body(&src, "IOReturn BeringiaAudioUserClient::methodWrite(");
        assert!(write.contains("length > pageBytes"));
        assert!(write.contains("args->structureInputDescriptor"));
        assert!(src.contains("constexpr uint32_t pageBytes = 4096;"));
    }

    #[test]
    fn without_the_host_call_the_plugin_never_loads() {
        let src = src();
        let start = body(&src, "bool BeringiaAudio::start(");
        assert!(start.find("BERINGIA_CALL_AUDIO_WRITE, 0, 0").unwrap() < start.find("registerService()").unwrap());
        assert!(Regex::new(r"if \(probe < 0\) \{[^}]*return false;")
            .unwrap()
            .is_match(start));
    }

    #[test]
    fn it_declares_its_kmod_info_for_the_kernel_collection() {
        assert!(src().contains("KMOD_EXPLICIT_DECL(com.beringia.audio, \"1.0.0\""));
        assert_eq!(
            plist(&format!("{KEXT}/Info.plist"))["CFBundleIdentifier"].as_string(),
            Some("com.beringia.audio")
        );
    }

    #[test]
    fn one_client_and_a_close_resets_the_stream() {
        let src = src();
        assert!(body(&src, "bool BeringiaAudio::attachClient(").contains("ok = !fClient;"));
        let detach = body(&src, "void BeringiaAudio::detachClient(");
        assert!(detach.contains("BERINGIA_CALL_AUDIO_WRITE, 0, 0"));
        assert!(body(&src, "IOReturn BeringiaAudioUserClient::clientClose(").contains("detachClient(this)"));
    }
}

/// With the remote Metal device the plug-in leaves the local Vulkan driver unloaded (boot-speed plan, Task 5.8):
/// every Metal process spent about 0.5 s of CPU loading lavapipe at its start, unused.
mod metal_switch {
    use super::*;

    #[test]
    fn it_exports_which_way_it_goes() {
        let p = read("patches/xnulinux/0009-xnu-m2v-remote-tell-the-plugin-which-way.patch");
        assert!(p.contains(
            "+__attribute__((visibility(\"default\"))) int xm2v_switch_remote(void) { return xs_remote() == 1; }"
        ));
        assert!(p.contains("+++ b/gpu/xnu-m2v-remote/switch.c"));
    }

    #[test]
    fn it_asks_before_it_loads_the_local_driver() {
        let src = read("native/macos/metal-plugin/XnuCpuMetalPlugin.mm");
        let ask = src.find("dlsym(RTLD_DEFAULT, \"xm2v_switch_remote\")").unwrap();
        let load = src
            .find("void *directPfn = (directDylib.empty() || remote) ? nullptr : xcmLoadDirectDriver(directDylib);")
            .unwrap();
        assert!(ask < load);
        assert!(src.contains("if (!customDriver && !useVenus && !remote) configureLavapipeEnv();"));
    }
}

/// The CPU Metal device answers every way of asking for a pipeline state.
///
/// XcmBackendDevice is a subclass of Metal's own device class. A creation method it does not override is answered by
/// the base class, which hands the request to Apple's compiler; our functions mean nothing there, and the caller gets
/// nil. CoreAnimation asks with newComputePipelineStateWithDescriptor:error: and ends its process on nil ("Metal
/// failed to build compute pipeline"): in WindowServer that ended the login session at the first window that needed
/// the pipeline (run 20261212-133626).
mod metal_device_selectors {
    use super::*;
    use std::collections::HashMap;

    /// Each way a client can ask the device for a compute or render pipeline state: what the protocol declares, and
    /// the descriptor-and-error form of the compute one, which the base class also answers.
    const PIPELINE_STATE_SELECTORS: [&str; 12] = [
        "newComputePipelineStateWithFunction:error:",
        "newComputePipelineStateWithFunction:options:reflection:error:",
        "newComputePipelineStateWithFunction:completionHandler:",
        "newComputePipelineStateWithFunction:options:completionHandler:",
        "newComputePipelineStateWithDescriptor:error:",
        "newComputePipelineStateWithDescriptor:options:reflection:error:",
        "newComputePipelineStateWithDescriptor:completionHandler:",
        "newComputePipelineStateWithDescriptor:options:completionHandler:",
        "newRenderPipelineStateWithDescriptor:error:",
        "newRenderPipelineStateWithDescriptor:options:reflection:error:",
        "newRenderPipelineStateWithDescriptor:completionHandler:",
        "newRenderPipelineStateWithDescriptor:options:completionHandler:",
    ];

    /// selector -> (function, type encoding) of the table XcmBackendDevice's methods are added from.
    fn device_entries() -> HashMap<String, (String, String)> {
        let src = read("native/macos/metal-plugin/XnuCpuMetalPlugin.mm");
        let start = src
            .find("objc_allocateClassPair(base, \"XcmBackendDevice\", 0)")
            .unwrap();
        let table_at = start + src[start..].find("static const Entry entries[] = {").unwrap();
        let table = &src[table_at..];
        let table = &table[..table.find("\n        };").unwrap()];
        Regex::new(r#"\{"([^"]+)", \(IMP\)(\w+), "([^"]+)"\}"#)
            .unwrap()
            .captures_iter(table)
            .map(|c| (c[1].to_string(), (c[2].to_string(), c[3].to_string())))
            .collect()
    }

    #[test]
    fn every_form_is_overridden() {
        let entries = device_entries();
        assert!(entries.len() > 100, "{}", entries.len());
        let missing: Vec<&str> = PIPELINE_STATE_SELECTORS
            .iter()
            .copied()
            .filter(|s| !entries.contains_key(*s))
            .collect();
        assert_eq!(missing, Vec::<&str>::new());
    }

    #[test]
    fn the_type_encodings_have_one_argument_per_colon() {
        let entries = device_entries();
        let digits = Regex::new(r"\d+").unwrap();
        for sel in PIPELINE_STATE_SELECTORS {
            let Some((_, types)) = entries.get(sel) else {
                continue;
            };
            // total size, self, _cmd, then the arguments
            let offsets = digits.find_iter(types).count();
            assert_eq!(offsets - 3, count(sel, ":"), "{sel} {types}");
            let want = if sel.ends_with("completionHandler:") { 'v' } else { '@' };
            assert_eq!(types.chars().next(), Some(want), "{sel} {types}");
        }
    }
}

/// VFX decides from the mesh alone that OpenSubdiv's patches draw it, and asks the device (`supportsTessellation`)
/// whether its draw may tessellate; a device that says no gets a deformed mesh with no elements and the draw indexes
/// the empty array. No Mac says no. Setup Assistant died so at the account screen, whose picture AvatarKit draws with
/// VFX (run 20261217-154832, VFX+0x15c380 under -[AVTSnapshotHelper newCGImageWithRenderer:…]). The device says yes
/// and draws what follows: the pipeline's tessellation state, the factor buffer and scale, and the patch draws go
/// through the bridge and the remote protocol to metal2vulkan, which has them.
mod tessellation {
    use super::*;

    const PLUGIN: &str = "native/macos/metal-plugin/XnuCpuMetalPlugin.mm";
    const HEADER: &str = "gpu/cpu-metal/src/m2v-bridge/include/xnu_m2v.h";
    const BRIDGE: &str = "gpu/cpu-metal/src/m2v-bridge/src/lib.rs";
    const PATCH: &str = "patches/xnulinux/0012-xnu-m2v-remote-tessellation.patch";
    const FUNCTIONS: [&str; 4] = [
        "xm2v_render_encoder_set_tessellation_factor_buffer",
        "xm2v_render_encoder_set_tessellation_factor_scale",
        "xm2v_render_encoder_draw_patches",
        "xm2v_render_encoder_draw_indexed_patches",
    ];

    fn method<'a>(src: &'a str, head: &str) -> &'a str {
        let at = src.find(head).unwrap_or_else(|| panic!("no {head}"));
        &src[at..at + src[at..].find("\n}\n").unwrap()]
    }

    #[test]
    fn the_bridge_declares_and_defines_the_four() {
        let (header, bridge) = (read(HEADER), read(BRIDGE));
        for f in FUNCTIONS {
            assert!(header.contains(&format!("{f}(")), "{f} is not in {HEADER}");
            assert!(
                bridge.contains(&format!("pub extern \"C\" fn {f}(")),
                "{f} is not in {BRIDGE}"
            );
        }
    }

    /// The remote client sends the descriptor's bytes whole, so the state rides at its end; the bridge's own copy of
    /// the struct has the same last field.
    #[test]
    fn the_pipeline_descriptor_ends_with_the_tessellation_state() {
        let header = read(HEADER);
        assert!(header.contains("} Xm2vTessellationDesc;"));
        let desc = &header[..header.find("} Xm2vRenderPipelineDesc;").unwrap()];
        let last = desc.trim_end().lines().last().unwrap().trim();
        assert_eq!(last, "Xm2vTessellationDesc tessellation;");
        let bridge = read(BRIDGE);
        let at = bridge.find("pub struct Xm2vRenderPipelineDesc {").unwrap();
        let body = &bridge[at..at + bridge[at..].find("\n}\n").unwrap()];
        assert_eq!(
            body.trim_end().lines().last().unwrap().trim(),
            "pub tessellation: Xm2vTessellationDesc,"
        );
        let new = method(&bridge, "pub extern \"C\" fn xm2v_render_pipeline_new(");
        assert!(new.contains("rpd.tessellation = Some("), "the state is not passed on");
    }

    #[test]
    fn the_remote_protocol_carries_the_four_after_the_stage_input() {
        let patch = read(PATCH);
        // the list as the patch leaves it: its context and what it adds
        let after: String = patch
            .lines()
            .filter(|l| !l.starts_with('-'))
            .collect::<Vec<_>>()
            .join("\n");
        let appended = &after[after.find("appended = [").expect("the appended operations")..];
        let at = |f: &str| appended.find(f).unwrap_or_else(|| panic!("{f} is not appended"));
        let mut last = at("xm2v_compute_encoder_set_stage_in_region");
        for f in FUNCTIONS {
            // "…draw_patches" is also the start of nothing else here: the indexed one is "draw_indexed_patches"
            let here = at(&format!("'{f}'"));
            assert!(last < here, "{f} is out of order");
            last = here;
        }
        let asserts = read("crates/gpud-loopclient/tests/c/display_readback.c");
        for (f, n) in FUNCTIONS.iter().zip(154..) {
            assert!(
                asserts.contains(&format!("OP_{f} == {n},")),
                "{f} is not asserted at {n}"
            );
        }
        assert!(asserts.contains("OP_COUNT == 158,"));
    }

    #[test]
    fn the_device_says_it_tessellates() {
        let src = read(PLUGIN);
        assert!(src.contains("{\"supportsTessellation\", (IMP)xcmDev_yes, \"B16@0:8\"},"));
    }

    /// VFX's tessellator copies the device's limit into the pipeline descriptor, whose setter refuses _MTLDevice's 0
    /// ("validateMaxTessellationFactor", abort under -[MTLRenderPipelineDescriptorInternal setMaxTessellationFactor:],
    /// run 20261217-161715). A Mac's limit is 64.
    #[test]
    fn the_device_states_the_largest_factor() {
        let src = read(PLUGIN);
        assert!(src.contains("static NSUInteger xcmDev_maxTessellationFactor(id, SEL) { return 64; }"));
        assert!(src.contains("{\"maxTessellationFactor\", (IMP)xcmDev_maxTessellationFactor, \"Q16@0:8\"},"));
    }

    #[test]
    fn the_pipeline_passes_the_tessellation_state_of_the_descriptor() {
        let src = read(PLUGIN);
        let body = method(
            &src,
            "static id xcmDev_newRenderPSO(id self, SEL, MTLRenderPipelineDescriptor *desc",
        );
        for p in [
            "desc.maxTessellationFactor",
            "desc.tessellationPartitionMode",
            "desc.tessellationFactorFormat",
            "desc.tessellationFactorStepFunction",
            "desc.tessellationOutputWindingOrder",
            "desc.tessellationControlPointIndexType",
            "desc.isTessellationFactorScaleEnabled",
        ] {
            assert!(body.contains(p), "{p} is not read");
        }
        assert!(body.contains("rd.tessellation.present = 1;"));
    }

    #[test]
    fn the_render_encoder_answers_the_factors_and_the_patch_draws() {
        let src = read(PLUGIN);
        let at = src.find("@implementation XcmRenderEncoder").unwrap();
        let class = &src[at..at + src[at..].find("\n@end\n").unwrap()];
        for (head, call) in [
            (
                "- (void)setTessellationFactorBuffer:(id<MTLBuffer>)buffer offset:(NSUInteger)offset instanceStride:(NSUInteger)instanceStride {",
                "xm2v_render_encoder_set_tessellation_factor_buffer(",
            ),
            (
                "- (void)setTessellationFactorScale:(float)scale {",
                "xm2v_render_encoder_set_tessellation_factor_scale(",
            ),
            (
                "- (void)drawPatches:(NSUInteger)numberOfPatchControlPoints patchStart:(NSUInteger)patchStart",
                "xm2v_render_encoder_draw_patches(",
            ),
            (
                "- (void)drawIndexedPatches:(NSUInteger)numberOfPatchControlPoints patchStart:(NSUInteger)patchStart",
                "xm2v_render_encoder_draw_indexed_patches(",
            ),
        ] {
            assert!(method(class, head).contains(call), "{head} does not call {call}");
        }
    }

    /// A buffer the draw reads stays alive until the command buffer has run, as an index buffer does.
    #[test]
    fn the_buffers_of_a_patch_draw_are_kept_for_the_command_buffer() {
        let src = read(PLUGIN);
        let at = src.find("@implementation XcmRenderEncoder").unwrap();
        let class = &src[at..at + src[at..].find("\n@end\n").unwrap()];
        let set = method(class, "- (void)setTessellationFactorBuffer:(id<MTLBuffer>)buffer");
        assert!(set.contains("[_cmdBuf retainResource:buffer]"));
        let indexed = method(
            class,
            "- (void)drawIndexedPatches:(NSUInteger)numberOfPatchControlPoints",
        );
        assert!(indexed.contains("[_cmdBuf retainResource:controlPointIndexBuffer]"));
        assert!(indexed.contains("[_cmdBuf retainResource:patchIndexBuffer]"));
    }
}

/// macOS's first-run chooser (Language Chooser) stops at "Pair Your Keyboard" unless it finds an attached keyboard and
/// pointer, and BeringiaHIDDevice (Transport "Virtual") is not one to it. It takes the NVRAM variables
/// lca_has_keyboard and lca_has_mouse instead (run 20261217-135904: set by hand, the chooser went on). The loader's
/// NVRAM is all macOS starts with, so they are in it, under the GUID `nvram` and /options show by default; the Apple
/// Secure Boot variables keep theirs. And Setup Assistant makes its own account's home on a disk image: the kernel
/// collection has the driver.
mod first_run {
    use super::*;

    #[test]
    fn the_loader_says_a_keyboard_and_a_pointer_are_attached() {
        let src = read("native/linux/loader/boot.c");
        assert!(
            src.contains("7C436110-AB2A-4BBB-A880-FE41995C9F82"),
            "no Apple common NVRAM GUID"
        );
        for name in ["lca_has_keyboard", "lca_has_mouse"] {
            assert!(
                src.contains(&format!("nvram_var(bank, off, apple_common, \"{name}\", \"1\", 1)")),
                "{name}"
            );
        }
        assert_eq!(
            count(&src, "nvram_var(bank, off, secure_boot, "),
            9,
            "the Secure Boot variables"
        );
    }

    #[test]
    fn the_kernel_collection_has_the_disk_image_driver() {
        let list = read("scripts/kc/full-system.kexts");
        let kexts: Vec<&str> = list
            .lines()
            .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
            .collect();
        let at = |k: &str| kexts.iter().position(|l| *l == k);
        let (storage, images) = (at("IOStorageFamily.kext"), at("AppleDiskImages2.kext"));
        assert!(images.is_some(), "AppleDiskImages2.kext is not in the list");
        assert!(storage < images, "AppleDiskImages2 links against IOStorageFamily");
    }

    /// Without IOBluetoothHCIController (it matches IOResources) bluetoothd waits forever for one, and with bluetoothd
    /// disabled IOBluetooth's clients can lose a wake-up and hang (Language Chooser, docs/current-issues.md).
    #[test]
    fn the_kernel_collection_has_the_bluetooth_family() {
        let list = read("scripts/kc/full-system.kexts");
        let kexts: Vec<&str> = list
            .lines()
            .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
            .collect();
        let at = |k: &str| kexts.iter().position(|l| *l == k);
        let bt = at("IOBluetoothFamily.kext");
        assert!(bt.is_some(), "IOBluetoothFamily.kext is not in the list");
        for dep in ["IOUSBHostFamily.kext", "IOReportFamily.kext"] {
            assert!(at(dep) < bt, "IOBluetoothFamily links against {dep}");
        }
    }
}

/// A compute kernel with [[stage_in]] attributes compiles only under the descriptor's stage input, and its caller
/// then sets the region the input is read over. The plugin passed neither: VFX's copy_generic and blend_generic were
/// refused, and Setup Assistant ended at the account screen, whose picture AvatarKit draws with them (run
/// 20261217-135904: "newComputePSODesc failed ... NeedsInput(StageInputDescriptor { attribute: 0 })", then
/// doesNotRecognizeSelector under VFX).
mod compute_stage_input {
    use super::*;

    const PLUGIN: &str = "native/macos/metal-plugin/XnuCpuMetalPlugin.mm";
    const HEADER: &str = "gpu/cpu-metal/src/m2v-bridge/include/xnu_m2v.h";
    const BRIDGE: &str = "gpu/cpu-metal/src/m2v-bridge/src/lib.rs";
    const FUNCTIONS: [&str; 2] = [
        "xm2v_compute_pipeline_new_with_stage_in",
        "xm2v_compute_encoder_set_stage_in_region",
    ];

    #[test]
    fn the_bridge_declares_and_defines_both() {
        let (header, bridge) = (read(HEADER), read(BRIDGE));
        for f in FUNCTIONS {
            assert!(header.contains(&format!("{f}(")), "{f} is not in {HEADER}");
            assert!(
                bridge.contains(&format!("pub extern \"C\" fn {f}(")),
                "{f} is not in {BRIDGE}"
            );
        }
        assert!(header.contains("} Xm2vStageInDesc;"));
    }

    #[test]
    fn the_remote_protocol_carries_them_after_the_earlier_operations() {
        let patch = read("patches/xnulinux/0011-xnu-m2v-remote-compute-stage-input.patch");
        let added: String = patch
            .lines()
            .filter(|l| l.starts_with('+'))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            added.contains("'Xm2vStageInDesc']"),
            "the descriptor is not a blob the generator carries"
        );
        let appended = &added[added.find("appended = [").expect("the appended operations")..];
        for f in FUNCTIONS {
            assert!(appended.contains(f), "{f} is not appended");
        }
    }

    /// The bundle's build links the plugin against the built bridge; one built before the bridge's source changed
    /// lacks what the source added (the first build of this change: "use of undeclared identifier
    /// 'xm2v_compute_pipeline_new_with_stage_in'").
    #[test]
    fn the_bundle_build_rebuilds_a_bridge_older_than_its_source() {
        let sh = read("gpu/cpu-metal/scripts/build-bundle.sh");
        let check = sh.find("-newer \"$m2v\"").expect("no check of the bridge's age");
        let build = sh
            .find("bash \"$here/scripts/build-m2v.sh\"")
            .expect("the bridge is not rebuilt");
        let used = sh.find("for f in \"$dist/m2v/lib/libxnu_m2v.dylib\"").unwrap();
        assert!(check < build && build < used);
    }

    #[test]
    fn the_device_passes_the_stage_input() {
        let src = read(PLUGIN);
        let at = src
            .find("static id xcmDev_newComputePSODesc(id self, SEL, MTLComputePipelineDescriptor *desc")
            .unwrap();
        let body = &src[at..at + src[at..].find("\n}\n").unwrap()];
        assert!(
            body.contains("desc.stageInputDescriptor"),
            "the descriptor's stage input is not read"
        );
        assert!(body.contains("xm2v_compute_pipeline_new_with_stage_in("));
    }

    #[test]
    fn the_compute_encoder_answers_the_stage_in_region() {
        let src = read(PLUGIN);
        let at = src.find("@implementation XcmComputeEncoder").unwrap();
        let body = &src[at..at + src[at..].find("\n@end").unwrap()];
        for sel in [
            "- (void)setStageInRegion:(MTLRegion)region",
            "- (void)setStageInRegionWithIndirectBuffer:(id<MTLBuffer>)indirectBuffer indirectBufferOffset:(NSUInteger)offset",
        ] {
            assert!(body.contains(sel), "XcmComputeEncoder has no {sel}");
        }
        assert!(body.contains("xm2v_compute_encoder_set_stage_in_region(_handle"));
    }
}

/// The hosted XNU creates work intervals as macOS 26.0's shipping kernel does: a CA_CLIENT work interval needs no
/// privilege (the published xnu-12377.1.9 asked PRIV_WORK_INTERVAL for every type, Sandbox refused it, and AppKit
/// aborted Spotlight's Apps window on a live scroll; docs/current-issues.md, 2026-12-12).
mod work_interval {
    use super::*;

    const PATCH: &str = "hosted/0071-ca-client-and-unrestricted-work-intervals-need-n.patch";

    #[test]
    fn the_patch_is_in_the_series() {
        assert!(series().iter().any(|p| p == PATCH));
    }

    #[test]
    fn ca_client_skips_the_privilege_and_unrestricted_is_checked_as_the_shipping_kernel_does() {
        let p = read(&format!("patches/xnu/{PATCH}"));
        assert!(p.contains("+\t\t\t} else if (wi_type != WORK_INTERVAL_TYPE_CA_CLIENT &&"));
        assert!(p.contains("+\t\t\tif (wi_flags & WORK_INTERVAL_FLAG_UNRESTRICTED) {"));
        assert!(p.contains("+\t\t\t\tif (!(wi_flags & WORK_INTERVAL_FLAG_GROUP)) {"));
        assert!(p.contains("bsd/kern/sys_work_interval.c"));
    }

    #[test]
    fn the_end_to_end_test_scrolls_the_apps_window_and_watches_spotlight() {
        let text = read("tests/e2e/chrome-desktop.sh");
        assert!(text.contains("res launchpad-scrolls PASS"));
        assert!(text.contains("open -a Apps"));
    }
}

/// A stackshot's waiting CPUs yield to the host (patches/xnu/hosted/0072): every hosted CPU spinning with interrupts
/// off froze a CPU in a disk host call, whose completion is a Linux interrupt, and the Linux watchdog panicked WSL
/// (2026-12-12 20:21 and 20:25: all CPUs in stackshot_aux_cpu_entry and mp_kdp_enter, one in host call 34).
mod stackshot {
    use super::*;

    const PATCH: &str = "hosted/0072-a-stackshot-s-waiting-cpus-yield-to-the-host.patch";

    fn patch() -> String {
        read(&format!("patches/xnu/{PATCH}"))
    }

    #[test]
    fn the_patch_is_in_the_series() {
        assert!(series().iter().any(|p| p == PATCH));
    }

    #[test]
    fn one_helper_yields_every_1024_turns() {
        let p = patch();
        assert!(p.contains("+beringia_spin_yield(unsigned int *spins)"));
        assert!(p.contains("+\tif (beringia_hosted() && (++*spins % 1024) == 0) {"));
    }

    #[test]
    fn the_debugger_entry_waits_yield_and_the_parked_cpus_still_do() {
        let p = patch();
        assert_eq!(
            count(&p, "+\t\t\tberingia_spin_yield(&beringia_spins);\n")
                + count(&p, "+\t\t\t\tberingia_spin_yield(&beringia_spins);\n")
                + count(&p, "+\t\tberingia_spin_yield(&beringia_spins);\n"),
            3
        );
    }

    #[test]
    fn the_stackshot_loop_wait_yields_on_x86() {
        assert!(patch().contains(
            "+#define loop_wait_noguard() { __builtin_ia32_pause(); \
             beringia_spin_yield(&beringia_stackshot_spins[cpu_number()]); }"
        ));
    }

    #[test]
    fn the_end_to_end_test_takes_stackshots_during_raw_disk_reads() {
        let text = read("tests/e2e/chrome-desktop.sh");
        assert!(text.contains("res stackshot-survives PASS"));
        assert!(text.contains("dd if=/dev/rdisk0"));
        assert!(text.contains("/usr/sbin/spindump -notarget"));
    }
}

/// A window that draws faster than its picture can be copied into its IOSurface: each completed command buffer queued
/// its own copy, the queue fell about 190 frames behind, and every queued command buffer kept the textures it had used
/// (five of Metal Performance Shaders' per frame in Language Chooser: 7.6 GB, the GPU's whole memory, on the
/// first-run screens; run 20261217-153322's trace). A copy that a later one will make again is not made.
mod superseded_surface_copies {
    use super::*;

    const PLUGIN: &str = "native/macos/metal-plugin/XnuCpuMetalPlugin.mm";

    fn body<'a>(text: &'a str, start: &str) -> &'a str {
        let from = text.find(start).unwrap_or_else(|| panic!("{start} is not in {PLUGIN}"));
        let rest = &text[from..];
        &rest[..rest.find("\n}\n").expect("the end of the method")]
    }

    #[test]
    fn a_copy_another_waits_to_make_is_skipped() {
        let text = read(PLUGIN);
        let sync = body(&text, "- (BOOL)syncToIOSurfaceUnlessSuperseded:(BOOL)maySkip {");
        let asked = sync
            .find("_syncAsked.fetch_add(1)")
            .expect("each request takes a number");
        let lock = sync.find("@synchronized(_sync)").expect("the surface's lock");
        let skip = sync
            .find("if (maySkip && _syncAsked.load() != ticket) return NO;")
            .expect("the skip");
        let copy = sync.find("IOSurfaceLock(").expect("the copy");
        assert!(asked < lock, "the number is taken before waiting for the lock");
        assert!(
            lock < skip && skip < copy,
            "the skip is under the lock, before the copy"
        );
    }

    #[test]
    fn only_the_copy_nobody_waits_for_may_be_skipped() {
        let text = read(PLUGIN);
        // commit's own wait, on its queue
        let commit = body(&text, "- (void)commit {");
        assert!(commit.contains("[self _flushIOSurfacesOnce:YES];"));
        // the caller that waits reads the surface when the call returns
        let wait = body(&text, "- (void)waitUntilCompleted {");
        assert!(wait.contains("[self _flushIOSurfacesOnce:NO];"));
        let plain = body(&text, "- (void)syncToIOSurface {");
        assert!(plain.contains("[self syncToIOSurfaceUnlessSuperseded:NO];"));
        let flush = body(&text, "- (void)_flushIOSurfacesOnce:(BOOL)maySkip {");
        assert!(flush.contains("[tex syncToIOSurfaceUnlessSuperseded:maySkip]"));
    }

    /// commit's queue may get to the flush first and skip a copy; a caller that then waits on the same command
    /// buffer reads the surface when its call returns, so the wait makes the copies that were left to others.
    #[test]
    fn a_wait_after_a_skipped_copy_makes_it() {
        let text = read(PLUGIN);
        let sync = body(&text, "- (BOOL)syncToIOSurfaceUnlessSuperseded:(BOOL)maySkip {");
        assert!(
            sync.contains("if (maySkip && _syncAsked.load() != ticket) return NO;"),
            "a skipped copy says so"
        );
        let flush = body(&text, "- (void)_flushIOSurfacesOnce:(BOOL)maySkip {");
        let skipped = flush
            .find("if (![tex syncToIOSurfaceUnlessSuperseded:maySkip]) [_skippedIOSurfaceTextures addObject:tex];")
            .expect("the textures whose copy was skipped are kept");
        let again = flush
            .find("for (XcmTexture *tex in _skippedIOSurfaceTextures) [tex syncToIOSurfaceUnlessSuperseded:NO];")
            .expect("a flush that may not skip makes them");
        let done = flush.find("if (_iosurfaceFlushed) return;").expect("the once");
        assert!(again < done, "before the return of a flush already made");
        assert!(done < skipped);
        assert!(
            text.contains("_skippedIOSurfaceTextures = [NSHashTable weakObjectsHashTable];"),
            "kept without holding them: a held texture is the memory the skip was made to free"
        );
    }

    /// Display 2's frames are taken where its canvas is copied (noteDisplay2Frame), and WindowServer renders one frame
    /// of it with two command buffers: one render pass in the first, the picture in the second, which is still being
    /// encoded when the first completes (run 20261219-002754: dirty at 4.8 ms and 5.1 to 5.6 ms, the first's copy
    /// from 6.9 ms, the second's from 36.6 ms). The copy after the first held the canvas's old picture, two frames
    /// back, and was shown as a frame before every real one: a moving window jumped back at every other frame. The
    /// first one's copy is left to the second; a second that is never committed makes the copy when it goes.
    #[test]
    fn display_2s_canvas_is_not_copied_while_a_later_command_buffer_writes_it() {
        let text = read(PLUGIN);
        let later = body(
            &text,
            "static bool xcmLaterWriterCopies(IOSurfaceRef surf, id cmdBuf, XcmSurfaceSync *sync) {",
        );
        for needed in [
            "writer != cmdBuf",
            "writerSync == sync",
            "![(id<XcmIOSurfaceWriting>)writer xcmIOSurfaceFlushDone]",
        ] {
            assert!(
                later.contains(needed),
                "{needed}: another, same remote texture, not yet copied"
            );
        }
        assert!(
            !later.contains("xcmCommitted"),
            "the second command buffer is still being encoded when the first completes"
        );
        let gone = body(&text, "- (void)dealloc { // XcmCommandBuffer");
        let owed = gone
            .find("if (!_iosurfaceFlushed)")
            .expect("a command buffer that goes without having copied");
        assert!(
            gone[owed..].contains("if (tex->_sync->leftToLater.load()) [tex syncToIOSurfaceUnlessSuperseded:NO];"),
            "makes the copies that were left to it"
        );
        let flush = body(&text, "- (void)_flushIOSurfacesOnce:(BOOL)maySkip {");
        let left = flush
            .find("if (maySkip && [tex isDisplay2Canvas] && !tex->_sync->leftToLater.exchange(true) &&")
            .expect("only a copy nobody waits for, only display 2's canvas, and never twice in a row");
        let kept = flush[left..]
            .find("[_skippedIOSurfaceTextures addObject:tex];")
            .expect("a wait on this command buffer still makes the copy");
        let copy = flush
            .find("if (![tex syncToIOSurfaceUnlessSuperseded:maySkip])")
            .expect("the copy");
        assert!(left < copy && left + kept < copy, "decided before the copy");
        let sync = body(&text, "- (BOOL)syncToIOSurfaceUnlessSuperseded:(BOOL)maySkip {");
        // where the copy begins, not where it ends: it takes 10 to 20 ms, the canvas's next frame begins within that,
        // and its first command buffer then made the stale copy again (16 of 246 frames, run 20261219-010418)
        let turn = sync
            .find("_sync->leftToLater.store(false);")
            .expect("a copy ends the turn: the next first command buffer may leave its own again");
        assert_eq!(sync.matches("_sync->leftToLater.store(false);").count(), 1);
        assert!(
            turn < sync.find("IOSurfaceLock(").expect("the copy"),
            "as the copy begins"
        );
        let note = body(
            &text,
            "- (void)noteDisplay2Frame:(uint32_t)seed composedAt:(uint64_t)composed {",
        );
        assert!(
            note.contains("[self isDisplay2Canvas]"),
            "the same canvases the frames are taken from"
        );
    }

    /// A frame of display 2 is stamped where it is composed, not where its copy ends: the copy takes 10 to 20 ms and
    /// the time to it varied from 20 to 70 ms (run 20261219-004308), too loose to say which window list the frame
    /// belongs to. The stamp is the counter at the first render pass into the canvas since its last copy.
    #[test]
    fn display_2s_frame_carries_the_time_its_canvas_was_first_drawn_into() {
        let text = read(PLUGIN);
        let dirty = body(&text, "- (void)markDirtyIOSurfaceTexture:(XcmTexture *)tex {");
        assert!(
            dirty.contains("tex->_sync->composedAt.compare_exchange_strong(none, __builtin_ia32_rdtsc());"),
            "only the first since the last copy"
        );
        let sync = body(&text, "- (BOOL)syncToIOSurfaceUnlessSuperseded:(BOOL)maySkip {");
        let taken = sync
            .find("uint64_t composed = _sync->composedAt.exchange(0);")
            .expect("the copy takes the stamp");
        let copy = sync.find("IOSurfaceLock(").expect("the copy");
        assert!(
            taken < copy,
            "before the copy: a render pass during it belongs to the next frame"
        );
        // a second copy of the same picture (a wait on the first command buffer made the one it had left to the
        // second, which then copies too) has the time of the first: 1 frame in 64 came without one (run
        // 20261219-011553) and was cut with the newest list
        assert!(sync.contains("if (composed) _sync->composedLast = composed; else composed = _sync->composedLast;"));
        assert!(sync.contains("if (ok) [self noteDisplay2Frame:regSeed composedAt:composed];"));
        let note = body(
            &text,
            "- (void)noteDisplay2Frame:(uint32_t)seed composedAt:(uint64_t)composed {",
        );
        assert!(note.contains("xm2v_texture_display2_frame(_handle, IOSurfaceGetID(_iosurface), seed, composed)"));
        let header = read("gpu/cpu-metal/src/m2v-bridge/include/xnu_m2v.h");
        assert!(header.contains(
            "bool xm2v_texture_display2_frame(const Xm2vTexture *tex, uint32_t surface_id, uint64_t seed, uint64_t time);"
        ));
    }
}
