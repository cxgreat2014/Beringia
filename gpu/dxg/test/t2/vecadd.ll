; SPDX-License-Identifier: GPL-2.0-or-later
; xnulinux gpu/xnu-m2v-remote/t2.metal's vecadd, written as AIR by hand (no Metal compiler on Linux):
; kernel void vecadd(device const float *a [[buffer(0)]], device const float *b [[buffer(1)]],
;                    device float *out [[buffer(2)]], uint id [[thread_position_in_grid]])
source_filename = "t2.metal"
target datalayout = "e-p:64:64:64-i1:8:8-i8:8:8-i16:16:16-i32:32:32-i64:64:64-f32:32:32-f64:64:64-v16:16:16-v24:32:32-v32:32:32-v48:64:64-v64:64:64-v96:128:128-v128:128:128-v192:256:256-v256:256:256-v512:512:512-v1024:1024:1024-n8:16:32"
target triple = "air64_v28-apple-macosx26.0.0"

define void @vecadd(ptr addrspace(1) noundef readonly %0, ptr addrspace(1) noundef readonly %1, ptr addrspace(1) noundef writeonly %2, i32 noundef %3) {
  %5 = zext i32 %3 to i64
  %6 = getelementptr inbounds float, ptr addrspace(1) %0, i64 %5
  %7 = load float, ptr addrspace(1) %6, align 4
  %8 = getelementptr inbounds float, ptr addrspace(1) %1, i64 %5
  %9 = load float, ptr addrspace(1) %8, align 4
  %10 = fadd fast float %7, %9
  %11 = getelementptr inbounds float, ptr addrspace(1) %2, i64 %5
  store float %10, ptr addrspace(1) %11, align 4
  ret void
}

!air.kernel = !{!0}
!0 = !{ptr @vecadd, !1, !2}
!1 = !{}
!2 = !{!3, !4, !5, !6}
!3 = !{i32 0, !"air.buffer", !"air.location_index", i32 0, i32 1, !"air.read", !"air.address_space", i32 1, !"air.arg_type_size", i32 4, !"air.arg_type_align_size", i32 4, !"air.arg_type_name", !"float", !"air.arg_name", !"a"}
!4 = !{i32 1, !"air.buffer", !"air.location_index", i32 1, i32 1, !"air.read", !"air.address_space", i32 1, !"air.arg_type_size", i32 4, !"air.arg_type_align_size", i32 4, !"air.arg_type_name", !"float", !"air.arg_name", !"b"}
!5 = !{i32 2, !"air.buffer", !"air.location_index", i32 2, i32 1, !"air.read_write", !"air.address_space", i32 1, !"air.arg_type_size", i32 4, !"air.arg_type_align_size", i32 4, !"air.arg_type_name", !"float", !"air.arg_name", !"out"}
!6 = !{i32 3, !"air.thread_position_in_grid", !"air.arg_type_name", !"uint", !"air.arg_name", !"id"}
!llvm.module.flags = !{!90, !91, !92, !93, !94, !95, !96, !97, !98}
!air.compile_options = !{!80, !81, !82}
!air.version = !{!83}
!air.language_version = !{!84}
!80 = !{!"air.compile.denorms_disable"}
!81 = !{!"air.compile.fast_math_enable"}
!82 = !{!"air.compile.framebuffer_fetch_enable"}
!83 = !{i32 2, i32 8, i32 0}
!84 = !{!"Metal", i32 4, i32 0, i32 0}
!90 = !{i32 2, !"SDK Version", [2 x i32] [i32 27, i32 0]}
!91 = !{i32 1, !"wchar_size", i32 4}
!92 = !{i32 7, !"frame-pointer", i32 2}
!93 = !{i32 7, !"air.max_device_buffers", i32 31}
!94 = !{i32 7, !"air.max_constant_buffers", i32 31}
!95 = !{i32 7, !"air.max_threadgroup_buffers", i32 31}
!96 = !{i32 7, !"air.max_textures", i32 128}
!97 = !{i32 7, !"air.max_read_write_textures", i32 8}
!98 = !{i32 7, !"air.max_samplers", i32 16}
