// SPDX-License-Identifier: GPL-2.0-only
//! The prelinked kernel's own tools (ADR 0015 step 6; were tools/kc/{macho,deps,skeleton,kpibind}.py): Beringia boots
//! its kernel with Apple's kexts as a legacy, kextcache-style prelinked kernel, linked on Linux with OpenCorePkg's
//! OcAppleKernelLib (tools/kc/kcinject.c, an external C program). This crate makes the empty prelinked kernel
//! ([`skeleton`]), orders the kexts ([`deps`]) and binds each kext's imports the way Apple's linker does
//! ([`kpibind`]); `beringia kc build` runs them and kcinject.
pub mod deps;
pub mod extract;
pub mod kpibind;
pub mod macho;
pub mod skeleton;
pub mod trustcache;
