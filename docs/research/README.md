<!-- SPDX-License-Identifier: GPL-2.0-only -->
# Research notes

Investigations, measurements and decisions, each as it was written on its date. They are **records, not current
documentation**: a note is not updated when the code moves on, so its paths, numbers and conclusions are those of its
day. A file that moved since is in [../paths-moved.txt](../paths-moved.txt); a removed one is in git history. Where a
later note or a fix supersedes one, the later note says so. What is true now is in [../../README.md](../../README.md),
[../current-issues.md](../current-issues.md) and [../architecture.md](../architecture.md). Many notes are in Chinese,
the language the work was done in.

The plans that these notes fed, with their state, are in [../superpowers/plans/INDEX.md](../superpowers/plans/INDEX.md).

## Bring-up milestones

- [M4 spike: linking Apple's kexts to Beringia's kernel (W1, decision G1)](m4-spike.md)
- [M5 userspace bring-up: from a RAM disk to launchd on BeringiaDisk](m5-userspace-bringup.md)
- [Gap analysis: Beringia against xnulinux and Darling](2026-12-01-gap-analysis.md)

## Hosted CPUs, the world switch and boot speed

- [Performance, limitations and safety nets as of 2026-12-02](2026-12-02-performance-and-limits.md)
- [托管 CPU 卡死：复现与判读](2026-12-06-hosted-cpu-wedge.md)
- [托管 CPU 卡死的根因：跨世界的死锁环（2026-12-08）](2026-12-08-cpu-wedge-cross-world-deadlock.md)
- [开机速度：时间花在哪里，以及不再陷入 hypervisor 的 world switch（2026-12-09）](2026-12-09-boot-speed.md)
- [开机的完整性能记录：方法、一次开机里 CPU 的去向、第一个根因（2026-12-12）](2026-12-12-boot-record.md)

## Display, GPU and the path to Windows

- [T13 display gate: what changed on 2026-12-03 and what is next](2026-12-03-display-gate.md)
- [144 Hz display branch: H1 evidence (2026-12-04)](2026-12-04-high-refresh.md)
- [单 daemon 设计：一个 Vulkan 设备、每客户端对象表、显示环与共享事件](2026-12-04-single-daemon.md)
- [Stage 4：把 buffer 放进 daemon 可映射的 XNU 页（零拷贝设计）](2026-12-04-stage4-zerocopy.md)
- [B7: display-ready ACK and pending PRESENT (design)](2026-12-05-b7-display-ready-ack.md)
- [Fused display readback ABI (2026-12-05)](2026-12-05-fused-display-readback.md)
- [Route C: WindowServer capture stack and implementation plan (2026-12-05)](2026-12-05-route-c-capture-plan.md)
- [Route C path coverage audit (2026-12-05)](2026-12-05-route-c-coverage-audit.md)
- [Route C V1: end-to-end runner and real-run gates (2026-12-05)](2026-12-05-route-c-update.md)
- [Route C V1 acceptance and status (2026-12-05)](2026-12-05-route-c-v1-acceptance.md)
- [T1: real WindowServer on the 144 Hz timebase (2026-12-05)](2026-12-05-t1-144-timing-run.md)
- [T2: fused display readback on real WindowServer (2026-12-05)](2026-12-05-t2-fused-display-run.md)
- [T3: upload+register on real WindowServer (2026-12-05)](2026-12-05-t3-upload-register-run.md)
- [T5/T6: pending PRESENT and deadline fault on real WindowServer (2026-12-05)](2026-12-05-t5-t6-pending-present.md)
- [B4 capability probe: is_vail_supported = 0 (2026-12-06)](2026-12-06-b4-capability-probe.md)
- [P1 GPU capture rate attribution (2026-12-06)](2026-12-06-p1-gpu-attribution.md)
- [P1 present root cause: per-command-buffer display readbacks (2026-12-06)](2026-12-06-p1-present-root-cause.md)
- [VAIL 能力复核：主机回报能力位为 0，ShareWithHost 被拒绝（2026-12-09、2026-12-12）](2026-12-06-vail-recheck.md)
- [Zero-copy direct write (Z1): protocol and acceptance gate (2026-12-06)](2026-12-06-zero-copy-protocol.md)
- [显示流畅度：P1 帧率低的三个根因与修复（2026-12-09）](2026-12-09-display-frame-rate.md)
- [Seamless windows, phase 0: what exists on the real machine (2026-12-13)](2026-12-13-seamless-windows-phase0.md)

## Boot screen and login

- [启动黑屏（guest 16–50 s）：呈现了什么，进度程序的窗口在不在](2026-12-06-boot-black-screen.md)
- [启动 UI 连续性：A 路线第一阶段决策（2026-12-07）](2026-12-06-boot-presentation-decision.md)
- [启动 UI 到显示 ring 的交接：呈现面 trace 证据](2026-12-06-boot-presentation-trace.md)
- [iop（DisplaySurfacePool）A/B：启动 UI 的换面没有被消除](2026-12-06-boot-ui-iop.md)
- [显示关联（+0x14c / FindDisplayPipeForService）与登录慢：根因调查（Phase 1）](2026-12-06-display-association-and-login-rootcause.md)
- [显示关联与登录停顿的验证 boot：判定](2026-12-06-display-association-boot.md)
- [开机黑屏与登录慢的根因：每次开机都是首次登录（2026-12-08）](2026-12-08-first-login-black-screen.md)

## The system image and installing

- [系统镜像根治：研究记录](2026-12-07-system-image-root-fix.md)
- [系统镜像对苹果清单的偏差全表：构建脚本审核（2026-12-12）](2026-12-12-image-audit.md)
- [镜像构建器第 0 阶段的可行性实验（2026-12-12 起）](2026-12-12-image-builder-phase0.md)
- [一键安装计划第 0 阶段：调研记录](2026-12-09-launcher-phase0.md)
- [安装器路线调研（2026-12-13 至 12-14，结题）](2026-12-14-installer-route.md)
- [Language Chooser stuck on a first boot: IOBluetooth's lost wake-up, and bluetoothd without its controller](2026-12-18-language-chooser-bluetooth.md)
- [WindowServer's abort on 2026-12-18: `beringia start` died of a hangup and took the renderer with it](2026-12-18-windowserver-abort.md)
- [The borderless and windows modes on a self-setup install: the window could not reach the agent](2026-12-18-window-modes-self-setup.md)
- [A carried window shakes and flashes while it is dragged: the list and the picture disagree](2026-12-18-drag-shake.md)

## The project: builds, branches, cleanup, audits

- [2026-12-04..06 工作日志](2026-12-04-06-worklog.md)
- [构建产物卫生与测试运行标准（spec）](2026-12-05-build-artifact-hygiene.md)
- [分支对账：work-gpu12、origin/main、work-144hz 对 main](2026-12-06-branch-reconciliation.md)
- [问题审计（当前与历史）：证据、根因状态与最小判别动作](2026-12-06-problem-audit.md)
- [2026-12-07 清理记录：旧树、run 和构建目录去了哪里](2026-12-07-cleanup-record.md)
