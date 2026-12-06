# 问题审计（当前与历史）：证据、根因状态与最小判别动作

2026-12-06。系统化调试 Phase 1 的全量问题审计：不新增 boot、不提出修复，逐条给出证据指针、根因状态与下一步最小判别动作。证据来源：`docs/current-issues.md`、各研究文档、r0 反编译 dump（仓库外）、两轮验证 boot（113855/114103）与 P1 性能记录。

分级：**已证（观测级）**／**假设（待验证）**／**未明**／**已修（机制已改）**。§12 单列被证据推翻的旧结论。

## 1. 启动 UI 黑屏（进度条 → 黑屏 + 光标）

**已证（观测级，H1）**。证据链：

- `sid 2`（启动 UI 的面）整轮只呈现一次（guest 14.75/18.9 s），登录显示配置后换为 sid 3/5 双缓冲且全黑；ring 打开时 pipe 停止往 fb 拷贝，fb 冻结（`20261206-052328` 系列、`20261206-062759`）。
- WindowServer 在 WSInitialize 阶段把 display 0 注册为 offline（`Setting offline display 0x00000000 main`，连续 5 次，uptime 15.8 s，栈到 `setup_virtual_framebuffers`），而 35 s 时 `display0`（IODisplayConnect + EDID）与 IOAccel 属性都在（run `20261206-113855`）。
- kext 的 2 s 早期 open 时 `IODisplay absent`，WindowServer 的 open 时 `present`（同 boot trace 4250/6525）。
- 机制：online byte（`IOFBConnect+0x9c bit0 = IODisplayForFramebuffer != 0`）在 CoreDisplay 构造 Framebuffer 时只算一次；离线则虚拟面路径，登录显示配置在虚拟面上换面，启动 UI 的面被留在旧面。

**下一步**：A/B（IODisplayConnect 提前到 2 s 早期 open 之前，或去掉那次诊断 open），以 `boot_ui_check --boot-window 30` 判定；预期 +14/+18 s 不再丢启动 UI 面。H2（DisplayPipe 在 fb regID 下未登记、pipe regID 0）与 H3（启动 UI 的呈现面）仍是独立待验证项。

## 2. 显示管道呈现（T13）

**决策点已观测，未修复**。GLOBAL-MAP §1 的三道闸：online byte（§1 的 H1）、pipe 独占（type-4 user client）、plane surface 绑定。`FindDisplayPipeForService` 找不到 fb regID 下的 DisplayPipe；dependent-ID、online 通知重发、重建 nub、创建顺序均已排除。当前桌面的像素经由自研 ring 路径（BeringiaDisplayPipe → gpud），与 CoreDisplay 的 DisplayPipe 是不同层。**下一步**：同 §1 的 A/B；之后 pipe 注册方向。

## 3. 登录慢（Dock 41–60 s、桌面 78–110 s）

**pcpu 未饱和已证（窗口内）；负载构成未解决**。

- 串行链每 5 s spawn 数在 25–30 s 崩到 1（023527），本轮再现 3.02 s 停顿（113855）；
- 样本（114103）：loadavg 12.5–15.9；前 12 进程 %cpu 合计均值 152.6%、峰值 245.9% / 400%；R21/S34/U17（~24% U）；
- **lsd 单核热点**：停顿里 96.8/97.3/99.8%（评审纠正了“无热点”的初版结论）；
- 预注册判据下只能写弱形式：pcpu 未饱和、U 状态等待存在、loadavg 拆分未解决；AmbientDisplayAgent 的 8 s 是 launchd 节流，不是阻塞。

**下一步**：停顿窗口 `sample`/`spindump`（含 lsd），拆分可运行 vs U 状态；在那之前不下“加 vCPU 无用”的结论。

## 4. ScreenCaptureKit 权限弹窗（capture-probe）

**机制已识别，消除路径未验证**。

- 弹窗不是 TCC 弹窗，而是 replayd 的“绕过系统私密窗口选择器”同意框（`SCREENCAPTUREKIT_USER_ALERT_TITLE/BODY`）。
- 已知跳过路径：entitlement `com.apple.private.screencapturekit.noprompt`（replayd 的 hasEntitlementToSkipAlert）；pref `forceBypassScreenCaptureAlert` 受 `os_variant_allows_internal_security_policies` 限制，release OS 不可用。boot args 有 `amfi_get_out_of_my_way=1`，ad-hoc 签 entitlement 可能被接受。
- 一次插桩 boot 因旧 dnsmasq lease 连到上一轮 guest 而失效，验证未完成。

**下一步**：干净 boot 后给 capture-probe 签 noprompt entitlement，观察 replayd 日志与 `SCREENCAPTUREKIT_USER_ALERT_*` 是否不再出现；phase B 的重启提供第二次捕获机会。

## 5. 帧率（P1 ≥55 capture fps，实测 ~6.8/9.05）

**传输层根因已定位；合成层瓶颈并行存在**。

- 远程 Metal 路径：WindowServer 76.4% `__psynch_cvwait`；XCM `wait_async` 15–16 ms、`get_bytes` 7–9 ms、`flush` 9–10 ms；每帧 5–9 个同步完成 → 7–10 fps。**8 vCPU 无帮助**（A 6.5/B 8.3 vs 基线 6.8/8.5）。
- 已修：daemon readback offload（patch 0005，A/B 未打补丁 FAIL 222 ms、打后 PASS 0.16–0.25 ms，ring tests PASS）。
- CPU 合成路径（Chrome/VRAM 的 perf 记录）：WindowServer 拖动时 140–177% CPU、4 vCPU 88–97% busy；iconservicesagent 1.1–2.0 核持续 8–9 分钟（新镜像重建图标缓存）；XNU fb write-back（patch 0063）与 VBL 均未提升帧率。
- 待做：B7 guest transaction gate、条件 Z1 direct write（readback-cost-runs 计划 Task 10–13）。

**下一步**：B7/Z1；图标缓存预热对 login 期 CPU 的影响待测。

## 6. mds 挂载卷后 crash-loop

**根因假设（卷模型）**：`MDSDiskStorePolicy.m:608` 断言（isROSP:0），单卷镜像无 boot volume group 的 Data 卷；mds 二进制受 DSMOS 保护，结论由日志推断。**下一步**：APFS 容器化（P3，System/Data/Preboot/VM）；期间 `BERINGIA_SHARES=none` 规避。

## 7. 网络（WSL 新连接中断、部分站点超时）

**宿主网络问题，非 Beringia**：macOS 运行期间 Linux 自身新 TCP 连接无应答、恢复于 XNU 停止后；证据指向 Windows 宿主到 internet 的代理/TUN 路径，不是 guest 网络设备。反连 SOCKS 代理可用。**下一步**：如要消除，需宿主侧代理路径测量；本项目内继续用代理参数。

## 8. iconservicesagent 与图标缓存

**图标已修**（Mesa 补丁）；iconservicesagent 仍 14× 重启（Metal 图标渲染）；缓存预热未证：`tools/disk/icon-caches.sh` 收割后安装，下一轮里该 store 被重建（怀疑只在匹配的 LaunchServices DB 下有效，未验证）。**下一步**：LS DB 与 store 一起收割，或复用已 boot 过的 golden 副本。

## 9. WSL 挂起（ring run 结束，一次）

**未明**：四次 ring run 中一次，run 已正常 halt/unload；候选负载是每 run 写 1.3–2.6 GB console log 到 `/mnt/c`（本轮 063602 为 2.6 GB）。已有 disk guard（低于 4 GiB 清理）。**下一步**：减少 ring run 的 console 量并观察是否再现。

## 10. hosted CPU halt 导致 VM 重置

**机制已修**：loader 转发残留向量、recall by NMI、debug knobs 复现三种路径；自然失败未复现。

## 11. WindowServer on CPU Metal

**已配置规避**：WindowServer sandbox 禁 JIT → llvmpipe 无法运行（单 CPU 下 200 s 未完成 login）；现 WindowServer 留在 VRAM 路径，Metal 只给应用。

## 12. 被证据修正的旧结论（审计要点）

| 旧结论 | 证据修正 |
|---|---|
| `+0x14c` 是 present 的闸门 | 只门控 `Display::Present` 的 **IOPresentment 事务收集** 与调试 dump；present 本身不受其门控（源码复核） |
| 登录慢“CPU 饱和是主因” | 本轮样本（18–51 s）pcpu 未饱和；但 loadavg 拆分未解决，只能写弱形式 |
| AmbientDisplayAgent 8 s spawn 卡顿 | launchd respawn 节流（`Pushing respawn out by 8 seconds`） |
| stable A/B 排除了显示配置 agent | override 是否在 guest 生效未验证，排除降为暂定 |
| iop（pool 预置）可带来连续性 | 换面照旧（sid 2 仍 n=1），与 `+0x14c=0` 的前置条件一致 |

## 13. 当前真正阻塞的三件事

1. **显示在线/关联**（H1/H2）：A/B connect-before-early-open，观测 offline 行是否消失、`--boot-window 30` 是否通过。
2. **登录停顿的等待对象**：spindump 拆分负载构成（含 lsd 单核），决定优化方向。
3. **SCK 弹窗消除**：干净 boot 上的 noprompt entitlement 验证（此前一次观测 boot 因旧 lease 失效）。
