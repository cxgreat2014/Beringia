; SPDX-License-Identifier: GPL-2.0-or-later
; xnulinux gpu/xnu-m2v-remote/t2.metal's vb_fragment, written as AIR by hand (no Metal compiler on Linux):
; struct U { float4 tint; };
; fragment float4 vb_fragment(VOut in [[stage_in]], constant U &u [[buffer(0)]], texture2d<float> t [[texture(0)]],
;                             sampler s [[sampler(0)]]) { return float4(in.color, 1) * u.tint + t.sample(s, float2(0.5, 0.5)); }
source_filename = "t2.metal"
target datalayout = "e-p:64:64:64-i1:8:8-i8:8:8-i16:16:16-i32:32:32-i64:64:64-f32:32:32-f64:64:64-v16:16:16-v24:32:32-v32:32:32-v48:64:64-v64:64:64-v96:128:128-v128:128:128-v192:256:256-v256:256:256-v512:512:512-v1024:1024:1024-n8:16:32"
target triple = "air64_v28-apple-macosx26.0.0"

define <4 x float> @vb_fragment(<4 x float> %0, <3 x float> %1, ptr addrspace(2) noundef readonly align 16 dereferenceable(16) %2, ptr addrspace(1) readonly %3, ptr addrspace(2) readonly %4) {
  %6 = load <4 x float>, ptr addrspace(2) %2, align 16
  %7 = shufflevector <3 x float> %1, <3 x float> poison, <4 x i32> <i32 0, i32 1, i32 2, i32 poison>
  %8 = insertelement <4 x float> %7, float 1.000000e+00, i64 3
  %9 = fmul fast <4 x float> %8, %6
  %10 = tail call { <4 x float>, i8 } @air.sample_texture_2d.v4f32(ptr addrspace(1) readonly %3, ptr addrspace(2) readonly %4, <2 x float> <float 5.000000e-01, float 5.000000e-01>, i1 true, <2 x i32> zeroinitializer, i1 false, float 0.000000e+00, float 0.000000e+00, i32 0)
  %11 = extractvalue { <4 x float>, i8 } %10, 0
  %12 = fadd fast <4 x float> %9, %11
  ret <4 x float> %12
}

declare { <4 x float>, i8 } @air.sample_texture_2d.v4f32(ptr addrspace(1) readonly, ptr addrspace(2) readonly, <2 x float>, i1, <2 x i32>, i1, float, float, i32)

!air.fragment = !{!0}
!0 = !{ptr @vb_fragment, !1, !3}
!1 = !{!2}
!2 = !{!"air.render_target", i32 0, i32 0, !"air.arg_type_name", !"float4"}
!3 = !{!4, !5, !6, !7, !8}
!4 = !{i32 0, !"air.position", !"air.center", !"air.no_perspective", !"air.arg_type_name", !"float4", !"air.arg_name", !"pos", !"air.arg_unused"}
!5 = !{i32 1, !"air.fragment_input", !"generated(5colorDv3_f)", !"air.center", !"air.perspective", !"air.arg_type_name", !"float3", !"air.arg_name", !"color"}
!6 = !{i32 2, !"air.buffer", !"air.buffer_size", i32 16, !"air.location_index", i32 0, i32 1, !"air.read", !"air.address_space", i32 2, !"air.arg_type_size", i32 16, !"air.arg_type_align_size", i32 16, !"air.arg_type_name", !"float4", !"air.arg_name", !"u"}
!7 = !{i32 3, !"air.texture", !"air.location_index", i32 0, i32 1, !"air.sample", !"air.arg_type_name", !"texture2d<float, sample>", !"air.arg_name", !"t"}
!8 = !{i32 4, !"air.sampler", !"air.location_index", i32 0, i32 1, !"air.arg_type_name", !"sampler", !"air.arg_name", !"s"}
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
