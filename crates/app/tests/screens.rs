// SPDX-License-Identifier: GPL-2.0-only
//! Each screen of the design canvas, driven through its accessibility tree with the scripted backend, light and dark.
use std::path::PathBuf;

use beringia_app::app::{App, Page, SettingsCat};
use beringia_app::backend::fake::FakeBackend;
use beringia_app::model::Action;
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;

fn app(script: &str, light: bool) -> App {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/scripts")
        .join(script);
    let mut a = App::new(Box::new(FakeBackend::from_script(&path).unwrap()));
    a.state.theme_pin = Some(light);
    a
}

fn harness(a: App) -> Harness<'static, App> {
    harness_sized(a, 800.0)
}

fn harness_tall(a: App) -> Harness<'static, App> {
    harness_sized(a, 1400.0)
}

fn harness_sized(a: App, height: f32) -> Harness<'static, App> {
    let mut h = Harness::builder().with_size(egui::vec2(1240.0, height)).build_ui_state(
        |ui, a: &mut App| {
            a.frame(ui);
        },
        a,
    );
    h.run();
    h
}

fn has(h: &Harness<'_, App>, labels: &[&str]) {
    for l in labels {
        assert!(
            h.query_all_by_label_contains(l).next().is_some(),
            "no {l:?} on the screen"
        );
    }
}

#[test]
fn overview_running() {
    for light in [true, false] {
        let h = harness(app("demo_running.json", light));
        has(
            &h,
            &[
                "我的 Mac",
                "正在运行",
                "Tahoe 26.5.1 (25F80)",
                "打开桌面",
                "窗口模式",
                "半融合",
                "睡眠",
                "重启",
                "关机",
            ],
        );
        has(
            &h,
            &[
                "处理器",
                "8 核",
                "内存",
                "8 GB",
                "1920 × 1080",
                "系统盘",
                "网络",
                "声音",
                "系统日志",
                "login complete",
            ],
        );
        has(
            &h,
            &[
                "App 内存",
                "联动内存",
                "被压缩",
                "已缓存文件",
                "已使用的交换",
                "每个核心",
            ],
        );
    }
}

#[test]
fn overview_off() {
    for light in [true, false] {
        let mut h = harness(app("demo_off.json", light));
        has(
            &h,
            &[
                "已关机",
                "启动前检查",
                "可以启动",
                "系统日志 · 上次运行",
                "正常关机",
                "macOS halted",
            ],
        );
        // Window-mode switcher stays visible even while Off so users can pick a mode before starting
        has(&h, &["窗口模式", "半融合", "融合模式"]);
        // the canvas has two: the disc over the picture and the capsule
        assert_eq!(h.query_all_by_label("启动").count(), 2);
        h.query_all_by_label("启动").next().unwrap().click();
        h.run();
        assert_eq!(h.state().backend_actions(), vec![Action::Start]);
        has(&h, &["正在启动"]);
    }
}

#[test]
fn settings() {
    for light in [true, false] {
        let mut a = app("demo_running.json", light);
        a.state.page = Page::Settings;
        let mut h = harness(a);
        // Default category: General & Appearance + all 6 master-detail categories in rail
        has(
            &h,
            &[
                "设置",
                "通用与外观",
                "处理器与内存",
                "显示与窗口模式",
                "共享文件夹",
                "声音与麦克风",
                "键盘、鼠标与启动",
                "语言",
                "外观",
                "1 项改动在重启后生效",
            ],
        );
        // Switch through Hardware, Display, Sound, Input categories via the left rail
        h.state_mut().state.settings_cat = SettingsCat::Hardware;
        h.run();
        has(&h, &["本机共 16 个逻辑处理器", "内存"]);
        h.state_mut().state.settings_cat = SettingsCat::Display;
        h.run();
        has(&h, &["分辨率", "刷新率", "144 Hz", "窗口模式"]);
        h.state_mut().state.settings_cat = SettingsCat::Sound;
        h.run();
        has(&h, &["输出", "输入", "麦克风"]);
        h.state_mut().state.settings_cat = SettingsCat::Input;
        h.run();
        has(
            &h,
            &["Windows 键用作 Command", "自然滚动", "滚动速度", "关闭桌面窗口时"],
        );
    }
}

/// G4: a change on the Settings page is written at once; one a running macOS reads at its start is counted.
#[test]
fn settings_changes_are_written() {
    let mut a = app("demo_running.json", true);
    a.state.page = Page::Settings;
    a.state.settings_cat = SettingsCat::Input;
    let mut h = harness(a);
    h.get_by_role_and_label(egui::accesskit::Role::Switch, "自然滚动")
        .click();
    h.run();
    assert_eq!(
        h.state().backend_actions(),
        vec![Action::Configure(vec![("input.natural_scroll".into(), "false".into())])]
    );
    assert!(
        !h.state().model.config.as_ref().unwrap().natural_scroll,
        "shown at once"
    );
    // the demo's own pending change; scrolling is not read at the start
    has(&h, &["1 项改动在重启后生效"]);
    h.state_mut().state.settings_cat = SettingsCat::Display;
    h.run();
    h.get_by_role_and_label(egui::accesskit::Role::RadioButton, "120 Hz")
        .click();
    h.run();
    h.run();
    has(&h, &["2 项改动在重启后生效"]);
}

/// Q-B3: the window mode is display.mode, set on the Settings page or with the overview's switch, whatever the
/// power state; live hot-switching takes effect immediately without incrementing pending restarts.
#[test]
fn the_window_mode_is_a_setting() {
    use beringia_app::model::WindowMode;
    let mut a = app("demo_running.json", true);
    a.state.page = Page::Settings;
    a.state.settings_cat = SettingsCat::Display;
    let mut h = harness(a);
    has(&h, &["窗口模式", "半融合", "融合模式"]);
    h.get_by_role_and_label(egui::accesskit::Role::RadioButton, "半融合")
        .click();
    h.run();
    h.run();
    assert_eq!(
        h.state().backend_actions(),
        vec![Action::Configure(vec![("display.mode".into(), "borderless".into())])]
    );
    assert_eq!(h.state().model.window_mode(), WindowMode::Borderless);
    // live hot-switch: display.mode does not require a restart, so pending count stays at the demo's 1
    has(&h, &["1 项改动在重启后生效"]);

    // the overview's switch stays clickable even while macOS is off
    let mut h = harness(app("demo_off.json", true));
    has(&h, &["窗口模式", "半融合", "融合模式"]);
    h.get_by_role_and_label(egui::accesskit::Role::RadioButton, "半融合")
        .click();
    h.run();
    assert_eq!(
        h.state().backend_actions(),
        vec![Action::Configure(vec![("display.mode".into(), "borderless".into())])]
    );
    // and while it runs, the switch writes it
    let mut h = harness(app("demo_running.json", true));
    h.get_by_role_and_label(egui::accesskit::Role::RadioButton, "半融合")
        .click();
    h.run();
    assert_eq!(
        h.state().backend_actions(),
        vec![Action::Configure(vec![("display.mode".into(), "borderless".into())])]
    );
}

/// The windows-only mode (display.mode windows): a third choice wherever the window mode is chosen.
#[test]
fn the_window_mode_offers_windows_only() {
    use beringia_app::model::WindowMode;
    let mut a = app("demo_running.json", true);
    a.state.page = Page::Settings;
    a.state.settings_cat = SettingsCat::Display;
    let mut h = harness(a);
    has(&h, &["窗口模式", "半融合", "融合模式"]);
    h.get_by_role_and_label(egui::accesskit::Role::RadioButton, "融合模式")
        .click();
    h.run();
    h.run();
    assert_eq!(
        h.state().backend_actions(),
        vec![Action::Configure(vec![("display.mode".into(), "windows".into())])]
    );
    assert_eq!(h.state().model.window_mode(), WindowMode::Windows);
    has(&h, &["1 项改动在重启后生效"]);

    // the overview's switch offers coherence mode while off as well
    let mut h = harness(app("demo_off.json", true));
    has(&h, &["窗口模式", "半融合", "融合模式"]);
    h.get_by_role_and_label(egui::accesskit::Role::RadioButton, "融合模式")
        .click();
    h.run();
    assert_eq!(
        h.state().backend_actions(),
        vec![Action::Configure(vec![("display.mode".into(), "windows".into())])]
    );
    let mut h = harness(app("demo_running.json", true));
    h.get_by_role_and_label(egui::accesskit::Role::RadioButton, "融合模式")
        .click();
    h.run();
    assert_eq!(
        h.state().backend_actions(),
        vec![Action::Configure(vec![("display.mode".into(), "windows".into())])]
    );
}

/// A click as a mouse makes it: the press and the release in frames of their own.
fn press_release(h: &mut Harness<'static, App>, role: egui::accesskit::Role, label: &str) {
    let c = h.get_by_role_and_label(role, label).rect().center();
    h.event(egui::Event::PointerMoved(c));
    h.run();
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos: c,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        });
        h.run();
    }
}

/// G4: the output device is chosen from Windows' active ones (or Windows' default); the configuration page's menus
/// open and take a choice.
#[test]
fn the_output_device() {
    let mut a = app("demo_off.json", true);
    a.state.page = Page::Settings;
    a.state.settings_cat = SettingsCat::Sound;
    let mut h = harness(a);
    h.state_mut().model.audio_outputs = vec!["扬声器 (Realtek Audio)".into(), "耳机 (USB)".into()];
    h.run();
    press_release(&mut h, egui::accesskit::Role::ComboBox, "输出");
    has(&h, &["Windows 默认设备", "扬声器 (Realtek Audio)"]);
    h.get_by_label("耳机 (USB)").click();
    h.run();
    assert_eq!(
        h.state().backend_actions(),
        vec![Action::Configure(vec![("sound.output".into(), "耳机 (USB)".into())])]
    );
    h.state_mut().state.settings_cat = SettingsCat::Display;
    h.run();
    press_release(&mut h, egui::accesskit::Role::ComboBox, "分辨率");
    h.get_by_label("2560 × 1440").click();
    h.run();
    let c = h.state().model.config.clone().unwrap();
    assert_eq!((c.width, c.height), (2560, 1440));
}

/// G4: more memory than WSL reserves opens the reservation sheet with .wslconfig's changes; agreeing is only
/// possible while macOS is off.
#[test]
fn memory_beyond_the_reservation() {
    for (script, off) in [("demo_off.json", true), ("demo_running.json", false)] {
        let mut a = app(script, true);
        a.state.page = Page::Settings;
        a.state.settings_cat = SettingsCat::Hardware;
        let mut h = harness(a);
        {
            let c = h.state_mut().model.config.as_mut().unwrap();
            (c.carve_gb, c.memory_gb, c.host_memory_gb) = (8, 8, 32);
        }
        h.run();
        // the slider's middle: 4 + (32 - 16 - 4) / 2 = 10 GB
        h.get_by_role_and_label(egui::accesskit::Role::Slider, "内存").click();
        h.run();
        h.run();
        assert_eq!(
            h.state().model.config.as_ref().unwrap().memory_gb,
            8,
            "not before the user agrees"
        );
        has(
            &h,
            &[
                "为 macOS 预留 10 GB 内存",
                ".wslconfig 的改动",
                "+ kernelCommandLine=memmap=3G$0x20000000 memmap=7G$0x200000000",
                "+ memory=18GB",
            ],
        );
        if off {
            h.get_by_label("修改并重启 WSL").click();
            h.run();
            assert_eq!(h.state().backend_actions(), vec![Action::ReserveMemory(10)]);
            assert!(h.state().state.reserve.is_none());
        } else {
            has(&h, &["先关闭 macOS 再修改"]);
            h.get_by_label("修改并重启 WSL").click();
            h.run();
            assert!(h.state().backend_actions().is_empty());
            h.get_by_label("取消").click();
            h.run();
            assert!(h.state().state.reserve.is_none());
        }
    }
}

/// Less memory than WSL reserves goes through the reservation too: reserved memory is Linux's and Windows' loss
/// whether macOS uses it or not, so only a smaller reservation gives it back.
#[test]
fn memory_below_the_reservation() {
    let mut a = app("demo_off.json", true);
    a.state.page = Page::Settings;
    a.state.settings_cat = SettingsCat::Hardware;
    let mut h = harness(a);
    {
        let c = h.state_mut().model.config.as_mut().unwrap();
        (c.carve_gb, c.memory_gb, c.host_memory_gb) = (12, 12, 32);
    }
    h.run();
    // the slider's middle: 4 + (32 - 16 - 4) / 2 = 10 GB, below the 12 reserved
    h.get_by_role_and_label(egui::accesskit::Role::Slider, "内存").click();
    h.run();
    h.run();
    assert_eq!(
        h.state().model.config.as_ref().unwrap().memory_gb,
        12,
        "not before the user agrees"
    );
    has(
        &h,
        &[
            "为 macOS 预留 10 GB 内存",
            "+ kernelCommandLine=memmap=3G$0x20000000 memmap=7G$0x200000000",
        ],
    );
    h.get_by_label("修改并重启 WSL").click();
    h.run();
    assert_eq!(h.state().backend_actions(), vec![Action::ReserveMemory(10)]);
}

/// Per-core load that could not be read is a dash with the reason, not bars at zero ("no invented numbers").
#[test]
fn per_core_unknown_is_a_dash() {
    let mut a = app("demo_running.json", true);
    if let Some(f) = a.model.figures.as_mut() {
        f.cores.clear();
    }
    let mut h = harness(a);
    {
        let m = &mut h.state_mut().model;
        if let Some(f) = m.figures.as_mut() {
            f.cores.clear();
        }
    }
    h.run();
    has(&h, &["每个核心 —"]);
}

/// G3.3: snapshots are taken, deleted and restored (restoring after a yes) only while macOS is off.
#[test]
fn snapshots() {
    use beringia_app::backend::Snapshot;
    for (script, off) in [("demo_off.json", true), ("demo_running.json", false)] {
        let mut a = app(script, true);
        a.state.page = Page::Storage;
        let mut h = harness(a);
        let snap = |id: &str, kind: &str| Snapshot {
            name: String::new(),
            when: format!("2026-12-{} 09:00", &id[6..8]),
            size_bytes: 1 << 30,
            id: id.into(),
            kind: kind.into(),
        };
        h.state_mut().model.snapshots = Some((
            true,
            vec![
                snap("20261214-090000", "daily"),
                snap("20261213-090000", "daily"),
                snap("20261212-090000", "manual"),
            ],
        ));
        h.run();
        has(&h, &["每日快照", "手动快照", "2026-12-14 09:00 · 自动"]);
        // 删除 is in a snapshot's context menu
        h.query_all_by_label("每日快照").nth(1).unwrap().click_secondary();
        h.run();
        h.get_by_label("删除").click();
        h.run();
        if !off {
            // the canvas's running storage: no row to take one, 删除 there but off
            assert!(h.query_by_label("现在拍一个快照").is_none());
            assert!(h.state().backend_actions().is_empty(), "nothing while macOS runs");
            continue;
        }
        h.get_by_label("拍摄").click();
        h.run();
        assert_eq!(
            h.state().backend_actions(),
            vec![Action::DeleteSnapshot("20261213-090000".into()), Action::TakeSnapshot]
        );
        h.query_all_by_label("恢复").nth(2).unwrap().click();
        h.run();
        has(&h, &["恢复到「手动快照 2026-12-12 09:00」？"]);
        assert_eq!(h.state().backend_actions().len(), 2, "not before the yes");
        h.query_all_by_label("恢复").last().unwrap().click();
        h.run();
        assert_eq!(
            h.state().backend_actions().last(),
            Some(&Action::RestoreSnapshot("20261212-090000".into()))
        );
    }
}

/// G3.3: 压缩 gives back what macOS trimmed, only while macOS is off.
#[test]
fn compact() {
    for (script, off) in [("demo_off.json", true), ("demo_running.json", false)] {
        let mut a = app(script, true);
        a.state.page = Page::Storage;
        let mut h = harness(a);
        h.get_by_label("压缩").click();
        h.run();
        let want = if off { vec![Action::CompactDisk] } else { vec![] };
        assert_eq!(h.state().backend_actions(), want);
    }
}

/// G3.3: 扩容 asks for the new size; it is refused while there are snapshots.
#[test]
fn grow() {
    for snaps in [false, true] {
        let mut a = app("demo_off.json", true);
        a.state.page = Page::Storage;
        let mut h = harness(a);
        if !snaps {
            h.state_mut().model.snapshots = Some((true, Vec::new()));
        }
        h.run();
        h.get_by_label("扩容…").click();
        h.run();
        has(&h, &["扩大系统盘"]);
        h.get_by_role_and_label(egui::accesskit::Role::Slider, "新大小").click();
        h.run();
        h.get_by_label("扩容").click();
        h.run();
        let acts = h.state().backend_actions();
        if snaps {
            has(&h, &["有快照时不能扩容：先删除快照"]);
            assert!(acts.is_empty());
        } else {
            let size = h.state().model.storage.disk.as_ref().unwrap().size_bytes;
            assert!(
                matches!(acts.as_slice(), [Action::GrowDisk(b)] if *b > size && b % (32 << 30) == 0),
                "{acts:?}"
            );
        }
    }
}

/// G5: 重新安装's first step downloads Apple's package and the KDK; 继续 starts, 暂停 pauses, the card shows the
/// progress and the check.
#[test]
fn reinstall_downloads() {
    use beringia_app::backend::Event;
    let mut a = app("demo_off.json", true);
    a.state.page = Page::Updates;
    let mut h = harness(a);
    h.get_by_label("继续").click();
    h.run();
    assert_eq!(h.state().backend_actions(), vec![Action::StartDownloads]);
    let dl = |name: &str, state: &str, done: u64, total: u64| Event::Download {
        name: name.into(),
        state: state.into(),
        done,
        total,
        error: String::new(),
    };
    h.state_mut().model.apply_all(vec![
        dl("macOS 26.5.1 (25F80)", "running", 9_000_000_000, 18_272_810_057),
        dl("Kernel Debug Kit 26.5.1 (25F80)", "idle", 0, 1_179_405_545),
    ]);
    h.run();
    has(&h, &["已下载 9.0 / 19.5 GB"]);
    // the update card above has its own 暂停: the reinstall card's is the last
    h.query_all_by_label("暂停").last().unwrap().click();
    h.run();
    assert_eq!(h.state().backend_actions().last(), Some(&Action::PauseDownloads));
    h.state_mut().model.apply_all(vec![
        dl("macOS 26.5.1 (25F80)", "done", 18_272_810_057, 18_272_810_057),
        dl("Kernel Debug Kit 26.5.1 (25F80)", "done", 1_179_405_545, 1_179_405_545),
    ]);
    h.run();
    has(&h, &["已核对 · 已下载 19.5 GB"]);
    // step 2: 继续 opens the new-disk sheet on 存储; the disk it makes is the install's
    h.query_all_by_label("继续").last().unwrap().click();
    h.run();
    assert_eq!(h.state().state.page, Page::Storage);
    assert!(h.state().state.new_disk && h.state().state.install.asked);
    let path = "D:\\Beringia\\新 Mac.vhdx";
    h.state_mut().state.new_disk = false;
    h.state_mut().state.install.disk = Some(path.into());
    h.state_mut().model.apply_all(vec![Event::Disk {
        path: path.into(),
        present: true,
        sparse: true,
        size_bytes: 128 << 30,
        used_bytes: 40 << 30,
    }]);
    h.state_mut().state.page = Page::Updates;
    h.run();
    has(&h, &[path]);
    // step 3: the first start, then (macOS off again) the snapshot
    let n = h.state().backend_actions().len();
    h.query_all_by_label("启动").last().unwrap().click();
    h.run();
    assert_eq!(h.state().backend_actions()[n..], [Action::Start]);
    h.state_mut().model.machine.power = beringia_app::model::machine::Power::Running {
        run_id: "r".into(),
        responding: true,
    };
    h.run();
    assert!(h.state().state.install.booted);
    h.state_mut().model.machine.power = beringia_app::model::machine::Power::Off { last: None };
    h.run();
    has(&h, &["已经启动过：关机后拍一个快照，作为安装后的起点。"]);
    h.query_all_by_label("拍摄").last().unwrap().click();
    h.run();
    assert_eq!(h.state().backend_actions().last(), Some(&Action::TakeSnapshot));
    has(&h, &["安装完成，快照已拍好。", "完成"]);
}

#[test]
fn storage() {
    for light in [true, false] {
        let mut a = app("demo_running.json", light);
        a.state.page = Page::Storage;
        let h = harness(a);
        has(
            &h,
            &[
                "存储",
                "在资源管理器中显示",
                "新建系统盘",
                "D:\\Beringia\\我的 Mac.vhdx",
                "磁盘文件",
                "移动…",
                "稀疏",
                "预制",
            ],
        );
        has(&h, &["扩容…", "压缩", "快照", "安装更新前", "恢复", "自动快照"]);
    }
}

#[test]
fn new_disk_sheet() {
    for light in [true, false] {
        let mut a = app("demo_running.json", light);
        a.state.page = Page::Storage;
        let mut h = harness(a);
        h.get_by_label("新建系统盘").click();
        h.run();
        has(
            &h,
            &[
                "新建一个 VHDX",
                "选择…",
                "文件名",
                "大小",
                "动态扩展 VHDX",
                "固定大小 VHDX",
                "取消",
                "创建",
            ],
        );
        h.get_by_label("取消").click();
        h.run();
        assert!(h.query_all_by_label_contains("固定大小 VHDX").next().is_none());
    }
}

#[test]
fn updates() {
    for light in [true, false] {
        let mut a = app("demo_running.json", light);
        a.state.page = Page::Updates;
        let h = harness(a);
        has(
            &h,
            &[
                "安装与更新",
                "有可用更新",
                "macOS 26.7.3 (25G342)",
                "暂停",
                "当前版本",
                "已是最新",
                "自动检查更新",
            ],
        );
        has(
            &h,
            &[
                "自动下载更新",
                "安装前自动建快照",
                "重新安装 macOS",
                "从苹果下载安装器",
                "新建系统盘",
                "第一次启动",
                "继续",
            ],
        );
    }
}

#[test]
fn queue_dev_mode_only() {
    let h = harness(app("demo_running.json", true));
    assert!(
        h.query_by_label("测试队列").is_none(),
        "no queue outside developer mode"
    );
    let mut a = app("demo_running.json", true);
    a.state.dev_mode = true;
    let mut h = harness(a);
    h.get_by_label("测试队列").click();
    h.run();
    has(
        &h,
        &[
            "暂停队列",
            "提交任务",
            "正在运行",
            "嫁接实验 3c",
            "等待中 · 按优先级",
            "显示验收",
            "机器事件",
        ],
    );
}

#[test]
fn wsl_down_is_shown() {
    // the state is shown on the screen; that it recovers by itself is tests/model.rs's wsl_down_then_up
    let h = harness(app("wsl_down.json", true));
    assert!(!h.state().model.wsl_up);
    has(&h, &["WSL 不可用"]);
}

/// G5: a newer Beringia release is offered and 更新 fetches it; 检查更新 asks again.
#[test]
fn beringia_update() {
    use beringia_app::backend::Event;
    use beringia_app::model::updates::Updates;
    let mut a = app("demo_off.json", true);
    a.state.page = Page::Updates;
    let mut h = harness(a);
    // after the script's own first events (its updates among them)
    h.state_mut().model.apply(Event::Updates(Updates {
        beringia_version: "0.1.0".into(),
        beringia_up_to_date: false,
        beringia_new: Some("0.2.0".into()),
        beringia_progress: String::new(),
        macos_available: None,
    }));
    h.run();
    has(&h, &["新版本 0.2.0", "当前版本", "0.1.0"]);
    h.get_by_label("更新").click();
    h.run();
    h.get_by_label("检查更新").click();
    h.run();
    assert_eq!(
        h.state().backend_actions(),
        vec![Action::UpdateBeringia, Action::CheckUpdates]
    );
}

/// G5: once the new program is in place the page says so, and offers nothing more.
#[test]
fn beringia_update_ready() {
    use beringia_app::backend::Event;
    use beringia_app::model::updates::Updates;
    let mut a = app("demo_off.json", true);
    a.state.page = Page::Updates;
    let mut h = harness(a);
    // after the script's own first events (its updates among them)
    h.state_mut().model.apply(Event::Updates(Updates {
        beringia_version: "0.1.0".into(),
        beringia_up_to_date: false,
        beringia_new: Some("0.2.0".into()),
        beringia_progress: "ready".into(),
        macos_available: None,
    }));
    h.run();
    has(&h, &["重新打开 Beringia 后生效"]);
    assert!(h.query_by_label("更新").is_none());
}

/// G5: 自动下载更新 starts the macOS update's download by itself, once, when there is one; off, it does not.
#[test]
fn auto_download_of_the_macos_update() {
    use beringia_app::backend::Event;
    for on in [true, false] {
        let mut a = app("demo_off.json", true);
        a.state.update_switches.auto_download = on;
        let mut h = harness(a);
        // a Mac on an older build than the one Beringia supports
        h.state_mut().model.apply(Event::Version {
            product: "26.0".into(),
            build: "25A353".into(),
        });
        h.run();
        h.run();
        let want = if on { vec![Action::StartDownloads] } else { vec![] };
        assert_eq!(h.state().backend_actions(), want, "auto_download {on}");
    }
}

/// G5c.4: the macOS update's card: 暂停 while its package downloads, 继续下载 when paused, 安装 once it is whole (with
/// the snapshot switch's choice), then the install's step in the card.
#[test]
fn the_macos_update_card_pauses_then_installs() {
    use beringia_app::backend::Event;
    use beringia_app::model::updates::MacosInstall;
    let mut a = app("demo_off.json", true);
    a.state.page = Page::Updates;
    let mut h = harness(a);
    let item = beringia_app::manifest::macos_update();
    let dl = |state: &str, done: u64| Event::Download {
        name: item.name.clone(),
        state: state.into(),
        done,
        total: item.size,
        error: String::new(),
    };
    h.state_mut().model.updates = None; // the script's demo card, not the manifest's
    h.state_mut().model.apply_all(vec![
        Event::Version {
            product: "26.0".into(),
            build: "25A353".into(),
        },
        dl("running", 1 << 30),
    ]);
    h.run();
    h.query_all_by_label("暂停").next().unwrap().click();
    h.run();
    assert_eq!(h.state().backend_actions().last(), Some(&Action::PauseDownloads));
    h.state_mut().model.apply_all(vec![dl("paused", 1 << 30)]);
    h.run();
    h.query_all_by_label("继续下载").next().unwrap().click();
    h.run();
    assert_eq!(h.state().backend_actions().last(), Some(&Action::StartDownloads));
    h.state_mut().model.apply_all(vec![dl("done", item.size)]);
    h.run();
    h.query_all_by_label("安装").next().unwrap().click();
    h.run();
    assert_eq!(
        h.state().backend_actions().last(),
        Some(&Action::InstallMacosUpdate { snapshot: true })
    );
    h.state_mut().model.apply_all(vec![Event::MacosInstall(MacosInstall {
        step: "cryptexes".into(),
        state: "running".into(),
        progress: 0.5,
        message: "the bootstrap boot".into(),
    })]);
    h.run();
    has(&h, &["还原系统映像"]);
}

// --- the first-run install (plan 2026-12-18-first-run-install, Task 5) ---

fn first_run(script: &str, light: bool) -> App {
    let mut a = app(script, light);
    a.state.lang = beringia_app::i18n::Lang::En;
    a.state.install_form.dir = "D:\\Beringia".into();
    a.state.install_form.free = Some(("D:\\Beringia".into(), 200 << 30));
    a
}

fn lacks(h: &Harness<'_, App>, labels: &[&str]) {
    for l in labels {
        assert!(
            h.query_all_by_label_contains(l).next().is_none(),
            "{l:?} is on the screen"
        );
    }
}

/// The key field (a text input, a password input while the key is hidden).
fn key_field<'a>(h: &'a Harness<'_, App>) -> egui_kittest::Node<'a> {
    use egui::accesskit::Role;
    h.query_by_role(Role::PasswordInput)
        .or_else(|| h.query_by_role(Role::TextInput))
        .expect("no key field")
}

fn type_key(h: &mut Harness<'_, App>, text: &str) {
    key_field(h).focus();
    h.run();
    key_field(h).type_text(text);
    h.run();
}

/// Click the control of that name (its text beside it is a label of the same words).
fn press(h: &mut Harness<'_, App>, label: &str) {
    use egui::accesskit::Role;
    use egui_kittest::kittest::NodeT;
    h.query_all_by_label(label)
        .find(|n| n.accesskit_node().role() != Role::Label)
        .unwrap_or_else(|| panic!("no control {label:?}"))
        .click();
    h.run();
}

#[test]
fn first_run_shows_the_form_not_the_pages() {
    for light in [true, false] {
        let h = harness(first_run("first_run.json", light));
        has(&h, &["Install Beringia", "Your key", "Where", "D:\\Beringia"]);
        press(&mut harness(first_run("first_run.json", light)), "Install");
        lacks(&h, &["Overview", "Storage", "Configuration"]);
        // this PC reserves the memory already: nothing of .wslconfig is asked
        lacks(&h, &["restart WSL"]);
    }
}

#[test]
fn install_is_disabled_until_the_key_has_64_characters() {
    let mut h = harness(first_run("first_run.json", true));
    type_key(&mut h, &"k".repeat(63));
    has(&h, &["63 of 64"]);
    press(&mut h, "Install");
    assert!(h.state().backend_actions().is_empty(), "a short key installs nothing");
    type_key(&mut h, "k");
    has(&h, &["64 of 64"]);
    press(&mut h, "Install");
    let acted = h.state().backend_actions();
    assert!(
        matches!(acted.last(), Some(Action::Install { dir, key: Some(_), package: None, .. }) if dir == "D:\\Beringia"),
        "{acted:?}"
    );
    assert!(
        !format!("{acted:?}").contains("kkkk"),
        "the key is not in the action's text"
    );
    // the page shows the stages now, and the install is remembered for the next start of the program
    has(&h, &["Download macOS 26.5.1 from Apple", "7.4 of 19.5 GB", "Pause"]);
    lacks(&h, &["Your key"]);
    assert!(h.state().state.install_pending);
    assert!(
        h.state().state.install_form.key.is_empty(),
        "the typed key is not kept once it is sent"
    );
}

#[test]
fn the_memory_section_shows_only_without_a_reservation() {
    let mut a = first_run("first_run_no_memory.json", true);
    // .wslconfig as it is now: the page shows what Install would make of it
    a.state.install_form.wslconfig = Some("[wsl2]\nmemory=8GB\n".into());
    let mut h = harness(a);
    has(
        &h,
        &[
            "Memory",
            "Change it and restart WSL",
            "memory=8GB",
            "memory=16GB",
            "memmap=3G$0x20000000",
        ],
    );
    type_key(&mut h, &"k".repeat(64));
    press(&mut h, "Install");
    assert!(
        h.state().backend_actions().is_empty(),
        "not before the user agrees to the restart"
    );
    press(&mut h, "Change it and restart WSL");
    press(&mut h, "Install");
    assert_eq!(h.state().backend_actions().len(), 1);
}

#[test]
fn a_drive_without_room_cannot_be_installed_to() {
    let mut a = first_run("first_run.json", true);
    a.state.install_form.free = Some(("D:\\Beringia".into(), 61 << 30));
    let mut h = harness(a);
    has(&h, &["61 GB free", "39 GB short"]);
    type_key(&mut h, &"k".repeat(64));
    press(&mut h, "Install");
    assert!(h.state().backend_actions().is_empty());
}

#[test]
fn a_pc_without_wsl_is_told_what_to_run() {
    let h = harness(first_run("first_run_no_wsl.json", true));
    has(&h, &["wsl --install"]);
    lacks(&h, &["Your key"]);
    assert!(h.query_all_by_label("Install").next().is_none());
}

#[test]
fn a_failed_stage_shows_its_reason_and_try_again() {
    for light in [true, false] {
        let mut a = first_run("first_run_failed.json", light);
        a.state.install_pending = true;
        let mut h = harness(a);
        has(
            &h,
            &[
                "drive D: has 3 GB free; the downloads need 12 GB more",
                "Try again",
                "Copy details",
            ],
        );
        press(&mut h, "Try again");
        let acted = h.state().backend_actions();
        assert!(
            matches!(acted.last(), Some(Action::Install { dir, key: None, .. }) if dir == "D:\\Beringia"),
            "{acted:?}"
        );
    }
}

#[test]
fn resumes_from_the_first_stage_not_done() {
    // the program was closed during an install: the distribution is there and beringia answers
    let mut a = first_run("first_run_resume.json", true);
    a.state.install_pending = true;
    let mut h = harness(a);
    has(&h, &["Install Beringia", "Continue"]);
    lacks(&h, &["Your key", "Overview"]);
    press(&mut h, "Continue");
    let acted = h.state().backend_actions();
    assert!(
        matches!(acted.last(), Some(Action::Install { dir, key: None, .. }) if dir == "D:\\Beringia"),
        "{acted:?}"
    );
}

#[test]
fn the_finished_install_offers_start() {
    let mut a = first_run("first_run_done.json", true);
    a.state.install_pending = true;
    let mut h = harness(a);
    has(&h, &["macOS is ready.", "choose a language and make your account"]);
    assert!(!h.state().state.install_pending, "a finished install is not pending");
    press(&mut h, "Start");
    assert_eq!(h.state().backend_actions().last(), Some(&Action::Start));
    // the pages are back
    has(&h, &["Overview"]);
    lacks(&h, &["macOS is ready."]);
}

#[test]
fn removing_beringia_asks_twice() {
    let mut a = app("demo_off.json", true);
    a.state.lang = beringia_app::i18n::Lang::En;
    a.state.page = Page::Updates;
    // not installed by this panel (a development tree): nothing of its to remove
    let mut none = app("demo_off.json", true);
    none.state.lang = beringia_app::i18n::Lang::En;
    none.state.page = Page::Updates;
    assert!(harness(none).query_by_label("Remove Beringia from this PC").is_none());
    a.state.install_form.dir = "D:\\Beringia".into();
    let mut h = harness_tall(a);
    has(&h, &["Remove Beringia from this PC"]);
    press(&mut h, "Remove…");
    assert!(h.state().backend_actions().is_empty(), "one press removes nothing");
    // the second press names what goes
    press(&mut h, "Remove Beringia for good");
    assert_eq!(
        h.state().backend_actions(),
        vec![Action::Uninstall {
            dir: "D:\\Beringia".into()
        }]
    );
    assert!(!h.state().state.install_pending);
}

// --- what the review found (2026-12-18) ---

#[test]
fn a_resumed_install_is_not_held_by_the_room_a_new_one_needs() {
    // the distribution and part of the downloads are on the drive already: 61 GB free is no reason to stop
    let mut a = first_run("first_run_resume.json", true);
    a.state.install_pending = true;
    a.state.install_form.free = Some(("D:\\Beringia".into(), 61 << 30));
    let mut h = harness(a);
    press(&mut h, "Continue");
    assert!(
        matches!(h.state().backend_actions().last(), Some(Action::Install { .. })),
        "{:?}",
        h.state().backend_actions()
    );
}

#[test]
fn a_failure_before_the_key_was_stored_keeps_the_key_field_and_the_folder() {
    let mut a = first_run("first_run_failed_early.json", true);
    a.state.install_pending = true;
    let mut h = harness_tall(a);
    has(&h, &["Try again", "Choose…", "Use a runtime package from a file…"]);
    type_key(&mut h, &"k".repeat(64));
    press(&mut h, "Try again");
    let acted = h.state().backend_actions();
    assert!(
        matches!(acted.last(), Some(Action::Install { key: Some(_), .. })),
        "{acted:?}"
    );
}

#[test]
fn a_failed_install_can_be_removed_to_start_over() {
    let mut a = first_run("first_run_failed.json", true);
    a.state.install_pending = true;
    let mut h = harness(a);
    press(&mut h, "Remove and start over…");
    assert!(h.state().backend_actions().is_empty(), "one press removes nothing");
    press(&mut h, "Remove Beringia for good");
    assert_eq!(
        h.state().backend_actions(),
        vec![Action::Uninstall {
            dir: "D:\\Beringia".into()
        }]
    );
    assert!(!h.state().state.install_pending);
}

#[test]
fn the_key_is_one_link_away() {
    // a new user has no key at hand: the page says where it is shown and opens that page
    let h = harness(first_run("first_run.json", true));
    has(&h, &["Get the key", "between the quotes after osk="]);
    let page = beringia_app::ui::install::KEY_PAGE;
    assert!(page.starts_with("https://github.com/kholia/OSX-KVM/blob/") && page.ends_with("#L50"));
}
