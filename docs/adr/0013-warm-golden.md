<!-- SPDX-License-Identifier: GPL-2.0-only -->
# ADR 0013：golden 是预热过的镜像

日期：2026-12-09。状态：已采纳，已实施（`9a8da79`、`3a335ee`、`5a57724`、`b08ea05`）。

## 背景

每个 run 启动 golden 的一份快照。

到 2026-12-08 为止，golden 是 `tools/disk/build-container.sh` 离线拼出来的容器，从没启动过；账户和托管设置由各个入口在每个 run 的快照里现写（`image patch gui-user`、`image patch hosted-settings`）。于是每个 run 都是这个系统的首次开机，也是这个账户的首次登录。

研究记录是 [../research/2026-12-08-first-login-black-screen.md](../research/2026-12-08-first-login-black-screen.md)。实测如下：

- **登录后约 27 s 黑屏。**
  - loginwindow 同步等 UserAccountUpdater 跑完。它的插件只对新用户运行，其中 DockUpdater 被 LaunchServices 数据库的 seeding 挡住约 21 s。
  - 之后 loginwindow 才让 launchd 派生 Dock、Finder、SystemUIServer。
  - 冷 run：`20261208-025945`、`20261208-032948`。
- **桌面出来之后系统仍然很忙。** 托管 CPU 在 60–210 s 之间 idle 为 0%，430 s 时仍只有 41–46%。
- **同一块盘第二次开机没有这些。** UserAccountUpdater 不运行，会话开始后 0.8–1.5 s 就派生 Dock，gui 域 23–25 s 退出 on-demand。run：`20261208-030415`、`20261208-033749`、`20261208-034053`。

## 决定

golden 是**预热过的镜像**，由 `tools/disk/warm-golden.sh COLD_IMAGE OUTPUT_IMAGE` 制作：

1. 把 `build-container.sh` 产出的容器（冷镜像）复制一份。
2. 把账户、自动登录、托管设置和 CoreDisplay 首选项写进去；这些原来由各入口在每个 run 里写。同时写入当前树的 CPU Metal bundle，预热那次开机要用。
3. 用客户入口的启动参数、GPU 显示路径和实时 viewer 启动一次，等首次开机和首次登录的工作做完。
   - 判据：每个托管 CPU 的 idle 连续两个统计窗口不低于 85%（`tools/disk/warm_settle.py`）。
   - 最少 300 s，最多 2400 s；超时就不封存。
4. 有序关机。
5. 把这一次的统一日志、launchd 日志留在预热 run 的目录里，并从镜像里清掉。
6. 读这次开机的统一日志（`tools/disk/warm-converged.py`）：还有只在头一回才做的事，就回到第 3 步再开一次（第二次起最少 120 s），最多 3 次；到那时还没收敛就不封存。然后清掉其余诊断报告。
   - 2026-12-12 增补，原因见 `docs/research/2026-12-12-boot-record.md` 第 9 节：第一次开机在后台取回动态壁纸的完整视频，之后的开机用的是这个文件，它的第一帧要等某次开机解码过才进缓存。只开一次就封存，每个 run 都要付这一次（登录后 Dock 的“桌面就绪”迟到约 40 s，loginwindow 的两个等待都等到超时）。
7. 检查（`tools/disk/warm-check.py`）：账户、自动登录、login keychain 都在，日志已经清空。
8. 在镜像旁边写 provenance 文件：冷镜像的 sha256、仓库提交、各次预热 run、时长、最后一次看到的 idle 窗口。然后 `chattr +i`。

配套的规则：

- `scripts/lib/env.sh` 的默认 golden 是 `$BERINGIA_ASSETS/system.warm.img`；`p1-gpu` 门控认这个名字。
- `scripts/run/disk-copy.sh` 不为旁边没有 `.provenance` 的镜像制作 run 的磁盘：那是没预热过的容器，没有账户。
- 入口不再在 run 的快照里建账户或写托管设置，守卫测试是 `tests/tools/test_entries_boot_the_golden_account.py`。`core-display-prefs.py` 和 `display-stable.py` 只作为某个 run 显式要求的覆盖。
- 每个 run 的补丁只剩两类：随提交变化的 CPU Metal bundle，以及测试自己的探针。预热之后由 Linux 写这块盘是可行的，run `20261208-034053` 验证了一次。
- e2e 的 `not-a-first-login` 检查（`beringia check login-check`，原 `tools/debug/login_check.py`）判定一个 run 确实不是首次登录：日志里只有一次开机，没有 `was newUser: true`，会话开始后 10 s 内派生 Dock。

## 结果

用预热镜像启动的 run `20261209-074641`，只写了 bundle：

- Dock 在 launchd 之后 22.1 s 派生，冷启动是 57 s；
- gui 域 31.3 s 退出 on-demand；
- 桌面从 guest 约 39 s 起密集出帧，冷启动约 60 s；
- 120–150 s 的窗口里 idle 是 88–95%。

预热本身：run `20261209-073412`，635 s 收尾，21 个窗口。

## 何时必须重新预热

- 冷镜像变了：`build-container.sh` 或它的输入变了。
- 写进镜像的账户或设置变了：`image patch gui-user`、`image patch hosted-settings`、`core-display-prefs.py` 的默认值。
- 机器身份变了。现在它是 loader 里的常量（`loader/boot.c:146-149`），预热时和各个 run 里相同。如果以后改成每次安装各不相同，预热就要按安装来做。

CPU Metal bundle 变了**不需要**重新预热：每个 run 用自己那棵树的 bundle 覆盖镜像里的。

## 已知的限制

- **`apfsck` 检查不了预热过的容器。** apfsprogs 的 `apfsck` 只输出 `Keybag entry: is too big.`，所以封存时只用 `apfs-volumes.py` 查卷，再加 `warm-check.py`。
- **预热要整机作业。** 一次真实的开机，大约 15 分钟，需要 WSL 上的模块和 GPU；CI 做不了。
- **不能逐位重现。** 镜像的内容取决于那一次开机；可追溯性靠 provenance 文件和预热 run 的证据。
- **开着网络预热。** 预热时网络是开的，和各入口一样；macOS 在这期间下载了什么，没有逐项审过。
- **仍然慢的部分。** 预热镜像上，从 launchd 到 loginwindow 就绪要 12–16 s，认证到会话要 3–6 s。这是 CPU 吞吐的问题，归开机速度计划。
