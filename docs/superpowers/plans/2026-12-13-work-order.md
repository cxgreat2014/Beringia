<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 工作顺序（2026-12-13 起）

用户 2026-12-13 定的顺序：

1. 先做 A 段（第 1–10 项）；
2. 再做 B 段（启动器、镜像构建器、cryptex 嫁接）；
3. 然后 C 段（声音延迟和麦克风）；向外 ssh 和屏幕共享已由用户 2026-12-13 移出；
4. 最后 D 段（其余问题），按本文的次序。

本文件代替 2026-12-12 的工作顺序（那一份的前四项：启动器窗口、声音、8 核、独立窗口的第 0 阶段，都已完成或在 A 段里继续）。

规则：

- 每完成一项，更新本文件、`docs/plan.md` 的表和 `docs/current-issues.md`，状态带证据（run id、提交、file:line）。
- 要开机验证的事合进尽量少的开机（用户 2026-12-12）。
- 说话和写报告用名字，不用代号。

**2026-12-13 用户再定**：整个项目先迁成 Rust，再做新功能（[ADR 0015](../../adr/0015-rust-first-layout.md)，
迁移路线 [2026-12-13-rust-migration.md](2026-12-13-rust-migration.md)）。所以 A 段剩下的第 8 项、第 9 项（应用存量复核）、
无边界窗口的实施（[2026-12-13-borderless-windows.md](2026-12-13-borderless-windows.md)）都排在迁移之后；B、C、D 段也在迁移之后。

**2026-12-14 用户再定**：先做 GUI v1.0（控制面板）和 macOS 26.5.1，再把无边界窗口提到迁移剩下的步骤之前；迁移停在第 6 步。

**状态（2026-12-15）**：
- 迁移第 1–6 步完成并合入（第 6 步 2026-12-15 验证通过，[迁移计划](2026-12-13-rust-migration.md)）；第 7–9 步未开始。
- 控制面板（GUI v1.0）、macOS 26.5.1 完成，见第 11 项；无边界模式完成，见第 7 项。
- A 段还剩第 3、8、9 项和新增的第 4b 项。
- 2026-12-15 逐项核对（用户要求确认哪些还要做）：第 12、13、18 项已随 macOS 26.5.1 的原生镜像完成；第 17 项用户撤掉；
  第 19 项按用户逐项确认删完；第 9、21、22、23 项先复核（并进下一次必须的开机，不单独开机）。

**2026-12-15 用户再定（接下来的次序）**：
1. 纯独立窗口模式（按 Q-B2 的方案 A）——迁移第 7 步之前；计划：[2026-12-15-windows-only-mode.md](2026-12-15-windows-only-mode.md)；已完成（runq `20261215-081418`）；
2. 迁移第 7–9 步（[迁移计划](2026-12-13-rust-migration.md)；各步草稿 2026-12-15 已按现状复核，开工时写细化计划）；
3. A 段剩下的：第 3、4b、4c–4f、8、9 项（第 4c–4f 项是客户路径问题，用户 2026-12-15 并入 A 段）。其中要排查的（第 3、4b–4f、9 项，
   连同 D 段第 21–23 项）合并成一组排查（用户 2026-12-15）：[2026-12-15-combined-investigations.md](2026-12-15-combined-investigations.md)；
   它的被动采集从纯独立窗口模式的验收开机起就挂在每次本来要做的开机上；
4. B 段（一键安装保持在迁移之后）、C 段、D 段，按本文次序。
要开机验证的仍合进尽量少的开机。

**2026-12-16 用户再定**（“use your order”，代替上面 2026-12-15 的次序）：
1. 迁移第 9 步 9a 第二组：离线分析工具（`beringia perf`）；
2. 第 9 步其余（9b：剩下的 Python 测试）和[安装全程不跑 Python](2026-12-15-no-python-install.md)的 Task 1–5（用户同日批准）——都不开机；
3. 用户 PC 上的自托管 CI runner，让开机验证进 CI（只在推送 main 和手动触发时跑，不跑 fork 的 PR）；
4. 一次合并开机（经 runner）：构建产物登记的 Rust 版（本地分支 `tmp/artifacts`，等开机验证才合入）、显示验收、e2e、
   不跑 Python 计划的 Task 6；
5. 伤及首批用户的问题：磁盘同步前卡住的关机、注销时 XNU panic、gpud 的崩溃（A 段第 3、4b–4f 项，
   [合并排查](2026-12-15-combined-investigations.md)）；
6. B 段：一键安装（面板里的主机准备、没有 macOS 的机器上的引导、预览版 v0.1.0、在干净的 Windows 上从下载装起的测试）；
7. 迁移第 7、8 步（用户看不到，不挡别的）；
8. 显示帧率（目标 144）；
9. C 段（声音延迟、麦克风），然后 D 段。
理由：开机只能在用户的 PC 上做，所以先做不开机的，再让开机自动化，发布前先修会丢数据的问题。

同日补充（用户）：第 3 项不做——不用 GitHub runner，开机由会话直接在用户 PC 上排队、看证据（第 4 项从 2026-12-16 晚开始，
检查树 `/home/solar/wt/check`）；第 6 项之前加上**没有独立显卡的机器**（B 段第 14 项）：首批用户多半是只有集成显卡的笔记本。

## A 段：正在做的和紧接着的（第 1–10 项）

- [x] **1. 合并任务 `20261213-040802`**（一个任务两次开机）：

  结果：
  - 端到端 26/26 通过（run `20261213-040812`）。
  - 辅助功能 API 对 TextEdit 的置前、移动、缩放、最小化、恢复、关闭全部成功（run `20261213-042057`）。
  - 真实应用的窗口在 WindowServer 里是应用交来的、与窗口一样大的 IOSurface（TextEdit 603x509），不是测试窗口那种
    Whippet Drawable；配对还要追这类画布的绘制（第 5 项）。

  任务原来的内容：
  - 端到端回归（boot-speed 5.10、插件的跟踪开关、捕获工具找设备的修正之后）；
  - 独立窗口：真实应用（TextEdit、计算器、Finder 窗口）有没有每个窗口一张 `CA Whippet Drawable`，WindowServer 画它的位置是否就是窗口的位置；
  - 辅助功能 API 对 TextEdit 窗口的缩放和关闭。
- [x] **2. 黄金镜像重建 `20261213-041331`**：

  结果（2026-12-13）：
  - 新镜像由 `d310f4f` 构建；预热三次开机后收敛（run `20261213-043102`、`20261213-044040`、`20261213-044309`）；旧黄金镜像和旧容器镜像已删除。
  - 新系统卷对照审计：根目录不再有 `AppleInternal`、`home`、`mnt`、`sw`、`Firmware`、`manifest.json`、`.TemporaryItems`；`System/Volumes` 下 9 个挂载点都在；硬链接保留（仅 `/System/Library/Frameworks` 下就有 1907 个多链接文件）；没有挡住共享缓存的文件。
  - 端到端 26/26（run `20261213-044636`）；两次客户开机到桌面可用 14.7、14.8 s（run `20261213-045915`、`20261213-050017`）。

  任务原来的内容：
  - 去掉镜像审计第 1–4、10 行的偏差（`f840f0f`）；
  - 新镜像封存后直接删旧镜像（CLAUDE.md 第 6 条）；
  - 在新镜像上：新系统卷对照审计检查、端到端测试、两次客户开机。
- [ ] **3. Windows 侧内存**（测量已做，原因待查）：

  测量（run `20261213-050144`，Windows 共 31.86 GB）：

  | 时刻 | `vmmemWSL` 私有内存 | Windows 空闲 |
  |---|---|---|
  | 开机前（macOS 没在跑） | 12.02 GB | 8.01 GB |
  | 桌面可用 | 15.83 GB | 5.56 GB |
  | 打开 TextEdit、计算器、Finder 后 | 19.89 GB | 3.65 GB |
  | 停机后 | 12.49 GB | |

  - 虚拟机工作进程 `vmwp` 的 GPU 内存，运行时：专用至少 1.4 GB、共享至少 1.9 GB（各取前几项）；停机后回到几十 MB。
  - 没在跑 macOS 时 WSL 也占 12 GB。Linux 自己用约 3.7 GB（`MemTotal` 8.13 GB 减 `MemFree` 4.39 GB），加上给 macOS
    划出的 8 GiB（`memmap`）。这 8 GiB 被以前的运行碰过之后，不会还给 Windows：这是推测，未核实。
  - 运行时私有内存超过 `memory=16GB` 约 3.9 GB，推测是 GPU 分配记在了虚拟机上，未核实。
  - 下一步：逐项核实；方向是 macOS 不运行时把那 8 GiB 还给 Windows。是否改划内存的方式，交用户定。
  - 用户 2026-12-15：先查清再定。并进下一次必须的开机：分别记下 Linux 自己、划出的 8 GiB 和虚拟机的 GPU 占用，再带证据给方案。

  原来的内容：重建任务的客户开机期间，从 Windows 侧实测 `vmmemWSL` 的私有内存和 GPU 占用，给出真实数字和超出 `memory=` 的部分是什么。
- [x] **4. 关机卡住**：修好后客户入口停机用 7 s（run `20261213-051113`，`stop.log`：`stopped in 7 s`）。内核 panic 那一项另列在
  `docs/current-issues.md`，放到 D 段的底层问题里查。

  - 关机卡顿报告（run `20261213-040812` 的，在 run `20261213-050144` 里用 `spindump -i` 解出）：卡在 `umount`，内核栈在
    `smbfs` 里；它是 Windows 共享的守护脚本（`tools/net/share-mount.sh`）在关机时卸载共享。
  - 客户入口 `desktop.sh` 收尾时先关网络、再关 macOS，SMB 服务器已经连不上，卸载就等到超时。已改成先关机、后关网络，
    并记录停机用了多少秒（`stop.log`）；`tests/tools/test_desktop_shutdown_order.py` 守住这个顺序。端到端测试一直是这个顺序。
  - 另发现一次关机时的内核 panic（`heap` 进程，`is_ept_pmap` 断言，135 次运行里 1 次），记入 `docs/current-issues.md`，
    根因待查。
- [ ] **4b. 偶发关机卡死**（2026-12-15 发现，客户路径）：2026-12-14、15 两天的 36 次关机里 4 次没停下，被升级后原样卸载
  （run `20261214-114758`、`20261214-210946`、`20261215-012340`、`20261215-032444`）。其中 3 次卡在 IOFramebuffer 处理
  paging-off 消息时等工作循环的锁，在 `syncing disks` 之前，所以是不干净的关机。证据和推理见 `docs/current-issues.md`。
  取栈的手段已做（`2c86576`、hosted 补丁 0077：`beringia stop` 升级前把全部内核线程栈写进 `<run>/stall-threads.txt`）；
  此后的关机还没再卡过。下一步：下次卡住时读 `stall-threads.txt`，找出占着锁的线程。

  原来的内容：在 macOS 里解出每次开机都有的 `shutdown_stall` 报告（`spindump -i`），找出卡在哪个进程、等什么。
- [ ] **4c. 注销时 XNU panic**：WindowServer 重启时在 IOAccelResource2::prepare 出错（run `20261214-232734`，
  `docs/current-issues.md`）。
- [ ] **4d. 无边界模式拖动慢、有残影**（用户试用，run `20261215-023247`）：当时同机在跑构建；先在没有构建的机器上重测拖动的更新率。
- [ ] **4e. WSL 运行 5.6 小时后自己重启**：内核开不了新的 hv_sock 通道（2026-12-15 00:57 前的 `wsl-console.log`，`docs/current-issues.md`）。
- [ ] **4f. 控制台通道断过一次**（无边界验收，runq `20261215-004715`）：观察是否再现，再现就取证。
- [x] **5. 窗口与画布配对**（结论：GPU 层取帧只覆盖一部分窗口）：

  - TextEdit 的窗口（603x509，位于 118,58）在 WindowServer 里是一张同样大小的画布，画在屏幕的同一位置，能和窗口列表对上。
    WindowServer 的 y 是从下往上数的：800 − 233 − 509 = 58（run `20261213-050144`）。
  - 计算器的窗口（230x408）在 WindowServer 里没有同样大小的画布，按画布去重的跟踪确认过（run `20261213-051207`）：它由
    WindowServer 把几层内容直接合成到屏幕上。
  - TextEdit 那张同时有 `flatten-surface`（压平后的画布）。WindowServer 自己会把内容不动的窗口压平
    （SkyLight 的 `persist_context_should_smart_flatten`、`UnFlattenWindow`），内容一动就取消，所以不能指望它给每个窗口一张。
    这是看符号名得出的判断，代码没读完（`_WSWindowOrSurfaceMustFlatten` 的反编译是坏的）。
  - 帧来源因此要用户重新定（第 7 项之前）。

  原来的内容：按第 1 项的结果，确认 GPU 层取帧时“哪张画布是哪个窗口”的办法对真实应用成立：画的位置、尺寸、叠放次序对上窗口列表。
- [x] **6. Windows 显示端**：整条链路第一次在真机上跑通（run `20261213-051207`）：
  - macOS 里捕获两个窗口，2788 帧，没有丢；gpud `surfaces=2`，确认 2777 帧、丢 11 帧；
  - WSLg 系统发行版里的 relay 发布 2785 帧、确认 2777 帧、丢 0；
  - Windows 上的 presenter 给每个窗口建了一个独立的 Windows 窗口（`mode=windows`）。
  - 帧率不够：两个窗口合计 23.2 帧/秒，每个约 12 帧。

  原来的内容：relay 加 Windows 上的 presenter，两个窗口，在真机上跑通（Route C 的 capture-presenter 那一段）。
- [x] **6a. 让每个窗口都有整窗画布**（结论：可行，代价是 WindowServer 主线程）：
  - 开关：WindowServer 的调试选项 `0x80000083` 让 `WSCAWindowBacking::UpdateFlatteningIfNeeded` 对每个窗口都压平
    （SkyLight `_WSFlatteningSetDebugOptions`，`__ZN17WSCAWindowBacking24UpdateFlatteningIfNeededEfbb` 的反编译）。
    客户端用 `SLSSetDebugOptions` 发，服务端先查调用进程有没有授权 `com.apple.private.CoreGraphics.debugging`
    （`debug_connection_permitted` 的反汇编，0x7ff809098c42），没有就回 1002。root 也一样被拒。
  - `tools/macos/ws-flatten` 带上这项授权（ad-hoc 签名；客户开机参数里的 `amfi_get_out_of_my_way=1` 允许）后返回 0。
  - 打开后，每个窗口都有一张与它一样大的压平画布，交给远程 Metal 设备：计算器 230x408、两个 Finder 窗口 920x436、
    测试窗口 640x400，菜单栏、菜单栏图标和 Dock 也各有一张。新开的 Finder 窗口那张画在 (209, 126)，与窗口列表一致
    （调试会话，run `20261213-053222`）。
  - 代价：WindowServer 主线程 3 秒采样里，空闲从 86%（2010/2338）降到 14%（299/2065），`Flatten` 占 612 个样本；不停动画的
    测试窗口每帧都重新压平，所以画布跟着内容变（由采样推断，未逐帧核对）。
  - 这次用的是交互调试会话：开一次机，经控制台通道反复试（用户 2026-12-13 提议），没有再一次一次开机。（用户 2026-12-13 在第 5、6 项之后选定，排在第 7 项前）：逆向 WindowServer 压平窗口的机制
  （SkyLight 的 `persist_context_should_smart_flatten`、`add_flattening_info_for_window`、`create_source_layer_for_flatten`、
  `UnFlattenWindow`），找能让所有窗口都先画到一张画布的办法，再开机核对计算器、Finder 这类窗口。
- [x] **6b. 无边界方案的小验证**（用户 2026-12-13 提出：macOS 桌面放在极窄边框的 Windows 窗口里，窗口拖出边界就成为 Windows
  上的独立窗口，拖回来又回到桌面；用户要先验证再定）。交互调试会话，run `20261213-054453`：
  - 第二块显示器：`tools/macos/vdisplay` 用 CoreGraphics 的 `CGVirtualDisplay` 建了一块 1920x1080 的虚拟显示器，
    放在主显示器右边 (1280, 0)。不用改显示驱动，以普通用户的 LaunchAgent 运行，不需要授权。WindowServer 也给它建了菜单栏。
  - 用 `tools/macos/ax-agent`（辅助功能）把 TextEdit 移到 (1500, 200)、测试窗口移到 (2100, 500)。WindowServer 把这块屏合成到
    两张 1920x1080 的画布上（交替使用），这两张画布在我们的远程 Metal 设备上；测试窗口画在屏内 x = 820，即全局 2100，
    位置一致。
  - WindowServer 主线程 3 秒采样里的空闲：动画窗口在第二块屏 83%；移回主屏 62%；去掉第二块屏 57%。窗口在第二块屏
    不增加负担，与“总是压平”的 14% 空闲完全不同。
  - 没验证的：用鼠标把窗口拖过两块屏的边界（绝对坐标指针要覆盖两块屏拼起来的坐标空间）；把第二块屏的画面送到
    Windows（gpud 导出它的画布）；第二块屏上的菜单栏和 Dock 怎么处理。
- [x] **7. 独立窗口第 1 阶段细化计划**：[2026-12-13-borderless-windows.md](2026-12-13-borderless-windows.md)（无边界加纯独立窗口，
  基于第二块虚拟显示器），交用户过目。原来的内容：，写完交用户过目再动工：
  - GPU 层取帧，由 gpud 直接输出窗口画面；
  - 每个窗口一个 Windows 窗口，带标题和图标；
  - 菜单栏可在配置里开关；
  - 整屏和独立窗口二选一，运行中可切换；
  - 先以 60 帧/秒验收。

  实施（2026-12-15）：无边界模式验收 8/8（runq `20261215-011253`），合入 `a30e95e` 并推送；用户试用（run
  `20261215-023247`）发现的问题见 `docs/current-issues.md`，其中两处已修好并验收（runq `20261215-051228`），拖动慢、有残影
  未查明。纯独立窗口模式按 Q-B2 的方案 A 做完并验收（runq `20261215-081418`）。
- [ ] **8. 辅助功能权限预先授予**：按 MDM 下发权限的方式写进镜像，随窗口代理一起做（用户 2026-12-13 的决定）。
  现状（2026-12-15）：随无边界模式按程序路径写进了镜像（`a30e95e`），MDM 方式还没做（`docs/current-issues.md`）。
- [ ] **9. 应用问题存量复核**（新黄金镜像上；2026-12-15：mds 那一条的前提是单卷镜像，现在是四卷容器，复核时看它还在不在）：
  - 复核 TextEdit 卡死、分享菜单图标、欢迎界面文字、卷挂上后 mds 崩溃循环、Safari；
  - 合进一次带记录的开机逐个复现，能复现的各自立项。
- [x] **10. 推送**：`f840f0f` 及之后的提交，快进推送 GitHub main。此后每次合入都推送；2026-12-15 GitHub main 在 `248643c`。

## B 段：一键使用和镜像（原第 17 项）

- [ ] **11. 一键启动器**（[计划](2026-12-09-one-click-launcher.md)）：

  现状（2026-12-15）：控制面板 `beringia-ui.exe` 取代了启动器（[control-panel.md](../../control-panel.md)）：开关机、实时画面和
  数字、VHDX 磁盘（扩容、压缩、快照）、设置生效、macOS 和 Beringia 的更新，2026-12-14 在真机上验收（run `20261214-101435`、
  `20261214-101536`、`20261214-151351`）。还没做：在没有系统的新机器上从下载装起、保留用户数据的 macOS 更新、发布流程。

  原来的内容：
  - 按用户“构建器、命令行和启动器一套 Rust 代码”的决定修订计划正文；
  - 发行包补上运行时（现在 `release.yml` 只打了 `tools/beringia` 和两份脚本）；
  - `beringia setup`、诊断包在真机上跑通。
- [ ] **12. Rust 镜像构建器第 0 阶段剩下的三项**（[计划](2026-12-12-image-builder.md)）：
  现状（2026-12-15 核对）：构建器的主体 2026-12-14 已提前做完（`beringia image build`，原生布局，26.5.1 的黄金镜像由它构建），
  迁移第 6 步把其余镜像工具也换成 Rust。
  - [x] 原生 cryptex 嫁接的 NVRAM 实验：随 26.5.1 做完（加载器在 `/chosen` 给 NVRAM bank，ADR 0016）；
  - [ ] S5（原生 Preboot 的完整文件清单）：只剩清单本身，不挡任何功能；
  - [ ] 偏差表交用户确认：完整的表在 [image-deviations.md](../../image-deviations.md)（2026-12-15），用户看过后定。
- [x] **13. 原生 cryptex 嫁接**：2026-12-14 随 26.5.1 完成：系统卷不带扩展映像的文件，Preboot 放苹果签名的 `os.dmg`、`app.dmg`，
  开机时嫁接（run `20261214-044823`：OS 和 App 都嫁接上，dyld 共享缓存来自 `/System/Cryptexes/OS`）；镜像审计第 5–8 行随旧构建器
  一起消失，现在的偏差只剩 [image-deviations.md](../../image-deviations.md) 第 1 节的三项。

- [ ] **14. 没有独立显卡的机器**（用户 2026-12-16）。现状（2026-12-16 读代码）：
  - 配置有 `display.path`（`gpu`、`software`，默认 `gpu`；`crates/core/src/config.rs:118`）；`software` 时 `beringia desktop`
    用 `beringia_metal=0 beringia_present=0` 开机（`crates/cli/src/desktop/desktop.rs:267`）。没有 `/dev/dxg` 时 `beringia doctor`
    报失败而不是改走软件路径（`crates/cli/src/host_check/doctor.rs:341`），要用户自己知道去改配置。
  - 软件路径的画面只在 `/dev/beringia-fb`，只有 `beringia-viewer` 显示；`beringia desktop` 起的是只显示 gpud 画面的
    `beringia-windows`，而且仍然走 `display-acceptance` 门控和它的 GPU 构建产物。所以 README“没有 GPU 时 macOS 用软件绘制”对普通
    用户未核实，多半没有窗口。
  - 只有集成显卡（Intel Iris Xe、AMD Radeon 核显）时 WSL 仍有 `/dev/dxg`，GPU 路径会启动，但只在 RTX 3060 Ti 上开发和测过：
    dozen 在这些驱动上缺不缺 gpud 要的特性、VAIL 呈现路径能不能用、核显加独显的笔记本选哪块卡（现在没有选择），都未核实。
  要做：
  - [ ] 自动选择：setup 和 doctor 探测 `/dev/dxg` 与 dozen 能否建出 gpud 要的设备（特性清单写进 doctor），不行就自动用软件路径并
    说明原因；配置里加选卡（`display.adapter`，默认高性能那块）；
  - [ ] 软件路径给用户一个窗口：`beringia desktop` 在软件路径下起 `beringia-viewer`（或让 `beringia-windows` 显示帧缓冲），门控和
    构建产物按路径分开，不再要求 GPU 的产物；
  - [ ] 测试：在用户 PC 上把 `display.path` 设成 `software` 跑一次桌面验收（并进下一次要开的机）；记下软件路径的帧率；
  - [ ] 集成显卡：用户 PC 上 `vulkaninfo` 经 dozen 列出的设备与特性记进文档；找一台只有核显的机器（或请首批用户）跑
    `beringia doctor --report` 和一次桌面验收；
  - [ ] README 与安装文档写清三种机器（独显、核显、没有可用 GPU）各自能得到什么。

## C 段：声音和远程

- [ ] **14. 声音延迟**：
  - 测量从 macOS 出声到 Windows 播放的延迟；
  - 欠载计数分成“声音结束”和“播放中断续”两类。
- [ ] **15. 麦克风**：Windows 的录音经同一通道进 macOS 的输入设备。
- ~~16. 向外 ssh 和屏幕共享~~：用户 2026-12-13 移出待办。

## D 段：其余，按此次序

- ~~17. 改名对照表~~：用户 2026-12-15 撤掉。
- [x] **18. cryptex 现状汇报**：已经原生嫁接，见第 13 项。
- [x] **19. 等用户逐项确认的删除**：用户 2026-12-15 逐项确认后删完：E: 上四个旧镜像（160 GB）、`beringia-work` 的遗留（约 37 GB；
  被引用的 `build144-*` 先归档到 E:）、`local.env` 和 `.wslconfig` 的备份、工作树 `main-integrate`。记录：
  [清理记录](../../research/2026-12-07-cleanup-record.md) 末节。自编内核文件：现在只有给模块编译用的原版配置源码树
  （`build/stock-kernel`），不在清单里。
- [ ] **20. 显示帧率**（[计划](2026-12-09-display-frame-rate.md)）：现 27–38 帧/秒（桌面窗口 36.0，run `20261214-160759`），拖动窗口每秒 16–23 次更新（`docs/current-issues.md` 的测量表），目标 144；Task 5–11、13。
- [ ] **21. macOS 运行时 WSL 自己的新连接卡住。**（证据是 12-04 的 run，之后网络改过：先复核。）
- [ ] **22. 开机遗留**（[开机速度计划](2026-12-08-boot-speed.md)）：
  - WindowServer 等 audiomxd 1.59 秒；
  - 偶发一个 CPU 起不来（约 1/16）：就是 `docs/current-issues.md` 里“托管 CPU 10 秒内没起来”那一条（已 4 次）；
  - 登录后全核满载约 20 秒（26.0 旧镜像上测的；现在 18 秒到桌面，先在 25F80 上重测）；
  - 缺页成本。
- [ ] **23. 底层小问题**：
  - 停机后 CPU 不回来（修复 `0ee4198` 之后没复现过，复核后可关）；
  - linux-apfs-rw 读压缩文件时 oops；
  - 远程设备上 metaltest 失败；
  - `tests/gpu/run.sh` 2b 一项检查失败。
- [ ] **24. 更后面**：30 分钟压力测试、CI、开发者工具（Xcode、Homebrew）测试。（两实例同时运行：用户 2026-12-15 说不再需要，它的内存问题不再追，验证任务里也不再跑。）

## 搁置（用户的决定或在用户那边）

- SIP 文件保护（`csrActiveConfig` 0x6d）暂缓。
- 许可问题在律师那边。
- 签名证书在发布前买。
