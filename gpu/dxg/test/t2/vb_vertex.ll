; SPDX-License-Identifier: GPL-2.0-or-later
; xnulinux gpu/xnu-m2v-remote/t2.metal's vb_vertex, written as AIR by hand (no Metal compiler on Linux):
; struct VIn { float2 pos [[attribute(0)]]; float3 color [[attribute(1)]]; };
; struct VOut { float4 pos [[position]]; float3 color; };
; vertex VOut vb_vertex(VIn in [[stage_in]]) { VOut o; o.pos = float4(in.pos, 0, 1); o.color = in.color; return o; }
source_filename = "t2.metal"
target datalayout = "e-p:64:64:64-i1:8:8-i8:8:8-i16:16:16-i32:32:32-i64:64:64-f32:32:32-f64:64:64-v16:16:16-v24:32:32-v32:32:32-v48:64:64-v64:64:64-v96:128:128-v128:128:128-v192:256:256-v256:256:256-v512:512:512-v1024:1024:1024-n8:16:32"
target triple = "air64_v28-apple-macosx26.0.0"

define <{ <4 x float>, <3 x float> }> @vb_vertex(<2 x float> %0, <3 x float> %1) {
  %3 = shufflevector <2 x float> %0, <2 x float> poison, <4 x i32> <i32 0, i32 1, i32 poison, i32 poison>
  %4 = shufflevector <4 x float> %3, <4 x float> <float poison, float poison, float 0.000000e+00, float 1.000000e+00>, <4 x i32> <i32 0, i32 1, i32 6, i32 7>
  %5 = insertvalue <{ <4 x float>, <3 x float> }> undef, <4 x float> %4, 0
  %6 = insertvalue <{ <4 x float>, <3 x float> }> %5, <3 x float> %1, 1
  ret <{ <4 x float>, <3 x float> }> %6
}

!air.vertex = !{!0}
!0 = !{ptr @vb_vertex, !1, !4}
!1 = !{!2, !3}
!2 = !{!"air.position", !"air.arg_type_name", !"float4", !"air.arg_name", !"pos"}
!3 = !{!"air.vertex_output", !"generated(5colorDv3_f)", !"air.arg_type_name", !"float3", !"air.arg_name", !"color"}
!4 = !{!5, !6}
!5 = !{i32 0, !"air.vertex_input", !"air.location_index", i32 0, i32 1, !"air.arg_type_name", !"float2", !"air.arg_name", !"pos"}
!6 = !{i32 1, !"air.vertex_input", !"air.location_index", i32 1, i32 1, !"air.arg_type_name", !"float3", !"air.arg_name", !"color"}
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
