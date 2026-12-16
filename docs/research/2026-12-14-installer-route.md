<!-- SPDX-License-Identifier: GPL-2.0-only -->
# 安装器路线调研（2026-12-13 至 12-14，结题）

问题：客户能不能用苹果自己的安装器（InstallAssistant.pkg）在 Beringia 上装 macOS。结论：现在不能；客户的系统改由
“苹果的完整更新包 + 我们的镜像构建器”在客户机器上生成（用户 2026-12-14 结题）。

## 看到了什么

| 项 | 结果 | 证据 |
|---|---|---|
| 安装器是否放行我们的平台 | 会：检查脚本在 `kern.hv_vmm_present==1` 时按虚拟机放行（`VMM-x86_64` 在 PlatformSupport.plist 里）；客体里 `kern.hv_vmm_present: 1`，`machdep.cpu.features` 含 VMM | run 20261213-232623 |
| 苹果目录里的 Intel 安装器 | `index-26-1.sucatalog`（2026-11-27）只有 26.6.2–26.7.3 与 27.x；27.x 不再支持 Intel | 目录本身 |
| 历史安装器还能否下载 | 26.0–26.6.1 的 InstallAssistant.pkg 全部 HTTP 403；26.6.2、26.7、26.7.1、26.7.2、26.7.3 为 200（The Apple Wiki “Firmware/Mac/26.x” 所列地址，2026-12-14 逐个 HEAD） | — |
| 内核源码 | 苹果公开的 XNU 到 26.5（`xnu-12377.121.6`，distribution-macOS `macos-265`）；26.6、26.7 没有 | GitHub apple-oss-distributions |
| 安装器里有什么（26.7.3，25G342） | `SharedSupport.dmg`（HFS+）里是完整更新资产：Intel 的 BaseSystem 只有补丁（`basesystem_patches/x86_64BaseSystem.dmg`，BXDIFF50），OS cryptex 是 RIDIFF10 补丁，系统文件是 pbzx 的 `payload.*`，`x86_64SURamDisk.dmg` 完整；安装程序本身要在 macOS 里运行 | 下载的包，2026-12-14 |
| 完整更新包 | Intel 的完整更新包（无前置版本）26.0–26.5.2 苹果仍全部提供（HTTP 200，16.9–18.3 GB） | The Apple Wiki “OTA Updates/Mac/<版本>” 所列地址，2026-12-14 |
| 有源码又能下载的最新版本 | 26.5.1（25F80）：内核 XNU 12377.121.6-2（Eclectic Light），源码 `xnu-12377.121.6`；26.5.2 的内核是 12377.121.10，无源码 | — |
| 我们的托管补丁换到 26.5 源码 | 75 个提交里 73 个直接可用，2 个冲突（`makedefs/MakeInc.def`、`osfmk/x86_64/monotonic_x86_64.c`） | 2026-12-13 试拣 |
| 原生 cryptex 嫁接 | 加载器像启动器一样交出带 Apple Secure Boot 变量的 NVRAM，XNU 用自己的 IODTNVRAM 之后，AppleImage4 验证通过，OS、App、pre-reboot OS 三个 cryptex 由 macOS 自己嫁接，dyld 从嫁接出的 Cryptexes/OS 取共享缓存，开机到桌面，0 panic；`os.clone.dmg` 用硬链接时 `graftdmg: 31`（EMLINK）停机 | run 20261213-232855、-235253、-235755 |

## 为什么不走安装器

1. 能下载的安装器（26.6.2 以上）没有对应的内核源码；我们的内核从源码构建，版本必须一致。
2. 在空白盘上运行安装器需要先有安装环境（BaseSystem 或更新用的 ramdisk），在包里只以补丁或要由我们的内核启动的形式存在，
   等于还是要我们启动一套苹果的系统环境，不比直接构建简单。

## 定下的路线（用户，2026-12-14）

- 目标版本 macOS 26.5.1（25F80）：内核迁到 `xnu-12377.121.6`，系统由镜像构建器用苹果的 26.5.1 完整更新包在用户机器上生成；
  原生 cryptex 布局一并采用。
- KDK 由工具从公开镜像 dortania/KdkSupportPkg 下载，核对苹果的包签名与证书链（到 Apple Root CA）后才用；用户也可指定自己从
  苹果下载的 KDK。26.5.1 的 KDK 已按此核实（签名有效，链到 Apple Root CA）。
- macOS 的更新随 Beringia 版本走，macOS 自带的系统更新关闭。
- 安装器路线等苹果公开对应版本的内核源码后再议。
