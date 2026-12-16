<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 开机黑屏与登录慢的根因：每次开机都是首次登录（2026-12-08）

状态：根因已由两对冷/热开机实验确认（第 6 节是第二对和计划 Task 1 的其余结果；计划 [../superpowers/plans/2026-12-08-warm-golden.md](../superpowers/plans/2026-12-08-warm-golden.md) 的 Task 1）。
接续 [2026-12-06-boot-black-screen.md](2026-12-06-boot-black-screen.md)：那份记录确定了黑来自 guest 提交的画面，没能判定窗口在不在；本记录从 macOS 自己的日志回答“这段时间系统在做什么”。
原始证据：run `20261208-021740` 的 `macos-logs/unifiedlog.jsonl.gz`（进程字段 `process`，时间字段 `timestamp`）；实验的两个 run 见第 4 节。没有原始行支撑的说法记“未核实”，推断标“推断”。

时间零点 t0 = launchd 的 hello 行（1796631495.797657，epoch s）。guest 时间 ≈ t + 3.5 s。

## 时间线（run 20261208-021740，P1，0x6f，4 个托管 CPU）
| t（s） | 事件（日志原文） |
|---|---|
| 3.21 / 3.34 / 4.03 | Installer Progress / WindowServer / loginwindow 的第一行 |
| 4.75→11.32、12.71→18.01 | loginwindow 的两段空档（6.6 s、5.2 s）；18.37 `Start session change listener` |
| 19.38 | SecurityAgent（自动登录认证）；22.86 `SASetSessionState`、logind `loginInitiated` |
| 23.02 | loginwindow `Creating login keychain /Users/beringia/Library/Keychains/login.keychain` |
| 23.33 | launchd（gui 域）`entering ondemand mode`；`pending spawn, domain in on-demand-only mode: com.apple.controlcenter`（共 42 行，到 37.92） |
| 23.81 | UserAccountUpdater 第一行；23.90 `Previous OS Build: nil, was newUser: true` |
| 25.04 / 27.14 / 31.41 / 39.95 | loginwindow `Dock connection error: Connection invalid` |
| 36.65 | UAU `Database was seeding; client will retry and block. This is not an error.` |
| 47.71 | UAU `LSFORBN: Caller wants reinitialization, updated store from generation 268898 to 535371` |
| 47.83 | `UAU Plugin com.apple.dock.DockUpdater User phase completed in 20.437073 seconds.` |
| 50.15 | `UAU Plugin com.apple.MiniBuddyLauncher User phase completed in 2.324054 seconds.`，这是 UAU 的最后一行 |
| 50.39 / 50.51 / 50.55 / 51.0 | Dock 第一行 / launchd `Successfully spawned SystemUIServer[414] because non-ipc demand` / Finder 第一行 / WallpaperAgent |
| 55.60 | loginwindow `signalSessionReady` |
| 66.84 | launchd（gui 域）`exiting ondemand mode` |
| 91.8 / 92.2 | Aqua LaunchAgent（redwindow、capture-probe）的第一行；桌面在 g≈96 可见（run 213750 的 viewer） |

## 判读
- 屏幕的四段见 `docs/research/2026-12-06-boot-black-screen.md`：
  - g 26.9：深色进度画面；
  - g 27.2–54.7：全黑加箭头光标；
  - g 55–96：(45,45,50) 深灰加等待光标；
  - g 96：桌面。
- **黑的那段，等于用户会话开始（t 23.3）到 Dock、Finder、WallpaperAgent 起来（t 50.4–51）。**
  - loginwindow 同步等 UserAccountUpdater 跑完（23.81→50.15，共 26.3 s）。
  - 其中 20.4 s 是 DockUpdater 插件被 LaunchServices 数据库的 “seeding” 挡住。
  - UAU 的插件只对新用户（或系统版本变了）运行：`was newUser: true`。
- **每次开机都是首次开机加首次登录**：每个 run 从 golden 的全新快照启动，账户由 `gui-user.py` 在每个 run 的镜像补丁里新建。login keychain 新建、UAU、LS 数据库 seeding、各种缓存，每次都从头做。
- **这段时间 CPU 是满的，不是在空等**。loader 的统计（`trace.txt`，每 30 s 一行）：
  - 第一个 30 s：idle 24–34%；
  - 第二个 30 s：idle 8.0–8.4%，每 CPU 每秒约 9,000 次主机调用（timer 约 2,000 + ipi 约 1,600 + irq 约 2,600 + other 约 3,300）。
- 登录期间日志量最大的是 trustd 和 lsd：
  - lsd：`SecKeyVerifySignature` 和 `SecTrustEvaluateIfNecessary` 各 2,893 行，另有 `CFURLCreateBookmarkData`；
  - trustd：`SecKeyVerifySignature` 9,981 行；`Malformed anchor records, not an array` 全程 11,423 行，另两个 run 是 11,921 和 12,136 行。
- trustd 在 5.26 s 的原文：`unable to read from /private/var/protected//trustd/AutoAsset.plist`、`Using system trust store 2025072000 instead of asset trust store 0`。
  - **未核实**：`Malformed anchor records` 是无害噪音，还是让验签变慢。Security 不在 ghidra-dump 里；dump 只有图形组件。
- 66.84 → 约 92 s：退出 on-demand 之后，RunAtLoad 的 agent（上百个小组件、壁纸、Siri 扩展）成批启动，CPU 仍然是满的。

## 假设与判别实验
- **H1**：黑屏和登录慢的主因，是每次开机都在做首次登录。
  - 实验：同一块盘连续开两次，其他都不变。runq 作业 `boot-cold-warm`（2026-12-08 02:59 提交）。
  - 预测：第二次 `was newUser: false`，DockUpdater 那 20 s 消失，会话开始到 Dock 只要几秒。
- **H2**：剩下的慢来自 CPU 吞吐：world switch 约 20 us，乘以每 CPU 每秒约 9,000 次，约占 18%；还有跨 CPU 唤醒。属于开机速度计划的 Task 2、3。
- **根治方向**（H1 成立的话）：golden 在构建期就完成首次开机和首次登录，即“热 golden”：账户在构建期创建，开机一次到桌面稳定，有序关机后封存。每个 run 的快照都从这个状态出发。不逐项伪造状态。

## 实验结果（2026-12-08 03:00–03:10）：同一块盘连续开两次，H1 成立
runq 作业 `boot-cold-warm`（2026-12-08 02:59 提交）；证据在 `/home/solar/beringia-work/evidence/` 下以 `boot-warm-` 开头的目录（其中 `runs.txt` 写着两个 run id，`job.log` 是作业记录，`gpud-cold.log`、`gpud-warm.log` 是 FRAME 行）。
- 冷：run `20261208-025945`；热：run `20261208-030415`。两者用同一块盘 `/dev/mapper/beringia-20261208-025945`；冷启动之后是有序关机（`XNU shut down and halted (launchd's path)`）。
- t 的零点是各自的 launchd hello 行；g 是 gpud FRAME 行里的 `guest_ns`。

| 事件 | 冷（首次） | 热（第二次） |
|---|---|---|
| loginwindow `Start session change listener` | t 20.23 | t 14.67 |
| 会话开始 `SASetSessionState` | t 26.30 | t 20.07 |
| 钥匙串 | `Creating login keychain` | 已有（`SecKeychainLogin result: 0`） |
| UserAccountUpdater | t 27.50→57.14，29.6 s；`was newUser: true`；DockUpdater 21.06 s | **一行也没有** |
| launchd 派生 Dock / SystemUIServer / Finder | t 57.81 / 57.91 / 57.97 | t 21.54 / 21.66 / 21.72 |
| 会话开始到 Dock | 31.5 s | 1.5 s |
| `signalSessionReady` | t 63.01 | t 26.74 |
| gui 域 `exiting ondemand mode` | t 65.61 | t 41.31 |
| gpud 第一个 PRESENT | g 24.6 | g 18.7 |
| 没有新画面的那一段（黑） | g 30.8→57.7，27 s，只有 3 个零星帧 | g 34.0→35.5，不到 2 s |
| 桌面开始密集出帧 | g 57.7–60.4 起 | g 35.5 起：12 s 里 375 帧 |
| trustd `Malformed anchor records` | 9,872 行 | 1,629 行 |
| 统一日志总行数 | 371,833 行 / 202 s | 252,888 行 / 230 s |

注意事项：
- 只做了一对。
- 热启动开始时主机 load 是 8.3，因为冷启动的日志解码刚跑完。
- GPU 路径下 `fbshot` 只拍得到内核的帧缓冲，所以屏幕状态用 gpud 的 FRAME 行来读。
- 作业自己的热启动 harvest 写错了：它用热 run 的 id 去找盘。后来手工从同一块盘重做了。

热启动里仍然慢的部分（对应 H2 和开机速度计划）：
- launchd 到 loginwindow 就绪：14.7 s；
- 认证到会话：5.4 s；
- Dock 派生到退出 on-demand：19.8 s。

## 根治方向：热 golden（计划见上）
1. **账户进 golden**：`gui-user.py` 改在 `build-container.sh` 里跑，不再放在每个 run 的补丁里。
2. **构建的最后一步**：
   - 用整份副本（不是快照）启动一次，等首次登录收尾；
   - 收尾判据：UAU 结束，gui 域退出 on-demand，lsd 不再 seeding，托管 CPU idle 高于阈值；
   - 有序关机；
   - `harvest.sh --clear` 清掉这次的日志和崩溃报告，保证每个 run 的日志只属于自己；
   - 这份副本就成为 golden；
   - 记下 provenance：构建 run 的 id、提交、sha256。
3. **每个 run 的补丁**只剩测试探针和随提交变化的 GPU bundle。`desktop.sh` 除 bundle 以外没有补丁。
4. **测试**：
   - 离线检查 golden 里账户、钥匙串、LS 数据库都在；
   - 新 run 的 UAU 没有输出；
   - 会话开始到 Dock 不超过若干秒，用 `timeline.py` 的做法做成门控。
5. **要先读清楚的**（不猜）：
   - 哪些首次登录的状态绑定机器身份：硬件 UUID、ByHost 首选项、keychain 的 key；
   - 时间跳变的影响；
   - Task 9 的 rootless 标志在 Data 卷上的情况；
   - `gui-user.py` 现在写了哪些东西。

## 6. 热 golden 计划 Task 1 的结果（2026-12-08 03:28–03:44）

作业名 `warm-t1`；证据在 `/home/solar/beringia-work/evidence/` 下以 `warm-t1-` 开头的目录。三次开机用同一块盘：
- 冷：run `20261208-032948`，430 s；
- 热：run `20261208-033749`；
- 第三次：run `20261208-034053`，在 Linux 往这块盘写入之后。三次的统一日志都在这个 run 的 `macos-logs` 里，按 boot_uuid 区分。

| 事件（t，launchd hello 之后的秒数） | 冷 | 热 | 第三次（Linux 写入之后） |
|---|---|---|---|
| UserAccountUpdater | 29.20→56.64，27.4 s；DockUpdater 20.99 s | 没有 | 没有 |
| 会话开始 `SASetSessionState` | 28.30 | 19.70 | 18.19 |
| launchd 派生 Dock | 57.11 | 20.62 | 18.97 |
| gui 域 `exiting ondemand mode` | 66.44 | 24.86 | 22.84 |
| 插件日志 `XnuCpuMetal` 的行数 | 196 | 70 | 45 |
| trustd `Malformed anchor records` | 11,466 | 2,182 | 1,808 |

- **第二对与第一对一致。** 第一对里热启动 41.31 s 才退出 on-demand，那次主机上正在解码日志；这次是 24.86 s。
- **预热之后由 Linux 写这块盘。** 用的是 P1 补丁的步骤：`copy-into.py` 重写 `/Library/GPUBundles/XnuCpuMetal.bundle`，`probe-daemon.py --aqua` 加一个 `org.beringia.windowlist`。
  - 返回 0。
  - 第三次开机正常：bundle 被加载（45 行），新探针运行（18 行），有序关机成功。
  - 只做了一次。
- **`apfsck`（apfsprogs）在写入前后都只输出一行** `Keybag entry: is too big.`，返回 1。
  - 它检查不了 macOS 启动过的容器。
  - 这个 keybag 是 macOS 在哪一步写的，未核实。
  - 封存后的检查不能靠它。
- **机器身份是常量**：`loader/boot.c:146-149` 的 `system_id` 是固定的 16 字节，注释写着以后应当每次安装各不相同。所以预热时和各个 run 里的 IOPlatformUUID 相同，两个实例也相同。
  - 设计备注：如果以后改成每次安装不同，预热也要按安装来做。
- **首次开机多久收尾。** 冷启动里托管 CPU 的 idle 占比（loader 每 30 s 的统计行，CPU 0–3 的范围）：

| 窗口 | idle |
|---|---|
| 0–30 s | 24–33% |
| 30–60 s | 11–17% |
| 60–210 s，共五个窗口 | 0.0–0.3% |
| 210–240 s | 21–26% |
| 240–270 s | 30–43% |
| 270–300 s | 43–50% |
| 300–330 s | 33–42% |
| 330–360 s | 49–55% |
| 360–390 s | 41–46% |

  - 到 430 s 还没有安静下来。安静时应当是 91–98%（`docs/current-issues.md:230-236`）。
  - 热启动在 120–150 s 时是 46–56%：第一次只开了 430 s，没做完的工作延续到了第二次。
  - 所以预热要等到 idle 连续高于阈值才封存，时长在预热时实测；现有记录里 iconservicesagent 要忙 8–9 分钟。
- **屏幕。** gpud 的 FRAME 行（g，秒）：
  - 冷：33.3→60.8 之间只有 3 帧，62.0–67.1 密集；
  - 热：29.7–35.0 密集；
  - 第三次：22.0–32.2 密集。
  - viewer 的逐帧 dump 在证据目录的 `viewer-cold`、`viewer-warm`、`viewer-third` 里，本节没有逐帧判读。
- 冷启动开始时主机 load 是 8.05，原因没有查。
