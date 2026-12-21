// SPDX-License-Identifier: GPL-2.0-or-later
/*
 * xnulinux's server.c (gpu/xnu-m2v-remote, at the commit gpu/dxg/scripts/xnulinux.sh pins, with patches/xnulinux),
 * compiled in unchanged: the only C of beringia-gpud (the user's choice, docs/adr/0015-rust-first-layout.md). Its socket
 * reads and writes, its threads, its device_open and its display images are beringia-gpud's Rust (hooks.h, made from
 * src/hooks.rs; xm2v_texture_display_register, which server.c's generated ops call, is defined there too), the 44 bridge
 * calls its trace notes are Rust's (trace.h, made from src/trace.rs), and
 * its main is the TCP mode's entry. What follows server.c are the few things Rust needs of its statics (glue.h).
 */
/* The system headers server.c and client.c use, before the redirections below: with _FORTIFY_SOURCE glibc defines recv
 * (and others) as inline wrappers in these headers, and a #define in force while they are read would rename the
 * wrapper itself into a C function of the hook's name, which server.c's calls would then reach instead of Rust's. */
#include <arpa/inet.h>
#include <errno.h>
#include <netdb.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <pthread.h>
#include <signal.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/uio.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#include "hooks.h"
#include "trace.h"
#include "glue.h"

#define recv gpud_recv
#define send gpud_send
#define pthread_create gpud_spawn
#define xm2v_device_open gpud_device_open
#define main bgr_server_tcp_main
#define XR_DISPLAY_ACQUIRE gpud_display_acquire
#define XR_DISPLAY_RELEASE gpud_display_release
#define XR_DISPLAY_UPLOAD gpud_display_upload
/* the bridge calls the trace notes and the frame budgets time (src/trace.rs, declared in trace.h) */
#define xm2v_library_new_with_data gpud_library_new_with_data
#define xm2v_library_new_function gpud_library_new_function
#define xm2v_library_new_extern_function gpud_library_new_extern_function
#define xm2v_library_new_function_specialized gpud_library_new_function_specialized
#define xm2v_library_new_function_specialized_zero_rest gpud_library_new_function_specialized_zero_rest
#define xm2v_library_new_function_with_descriptor gpud_library_new_function_with_descriptor
#define xm2v_render_pipeline_new gpud_render_pipeline_new
#define xm2v_compute_pipeline_new gpud_compute_pipeline_new
#define xm2v_compute_pipeline_new_with_linked gpud_compute_pipeline_new_with_linked
#define xm2v_texture_new gpud_texture_new
#define xm2v_buffer_new_texture gpud_buffer_new_texture
#define xm2v_buffer_new_linear_texture gpud_buffer_new_linear_texture
#define xm2v_texture_new_view gpud_texture_new_view
#define xm2v_texture_release gpud_texture_release
#define xm2v_texture_replace_region gpud_texture_replace_region
#define xm2v_texture_get_bytes gpud_texture_get_bytes
#define xm2v_command_buffer_new gpud_command_buffer_new
#define xm2v_command_buffer_release gpud_command_buffer_release
#define xm2v_command_buffer_commit gpud_command_buffer_commit
#define xm2v_command_buffer_wait_until_completed gpud_command_buffer_wait_until_completed
#define xm2v_render_encoder_new gpud_render_encoder_new
#define xm2v_render_encoder_set_pipeline gpud_render_encoder_set_pipeline
#define xm2v_render_encoder_set_vertex_texture gpud_render_encoder_set_vertex_texture
#define xm2v_render_encoder_set_fragment_texture gpud_render_encoder_set_fragment_texture
#define xm2v_render_encoder_use_texture gpud_render_encoder_use_texture
#define xm2v_render_encoder_set_scissor gpud_render_encoder_set_scissor
#define xm2v_render_encoder_set_viewport gpud_render_encoder_set_viewport
#define xm2v_render_encoder_draw_primitives gpud_render_encoder_draw_primitives
#define xm2v_render_encoder_draw_indexed_primitives gpud_render_encoder_draw_indexed_primitives
#define xm2v_render_encoder_end gpud_render_encoder_end
#define xm2v_compute_encoder_new gpud_compute_encoder_new
#define xm2v_compute_encoder_set_pipeline gpud_compute_encoder_set_pipeline
#define xm2v_compute_encoder_set_texture gpud_compute_encoder_set_texture
#define xm2v_compute_encoder_use_texture gpud_compute_encoder_use_texture
#define xm2v_compute_encoder_dispatch_threadgroups gpud_compute_encoder_dispatch_threadgroups
#define xm2v_compute_encoder_dispatch_threads gpud_compute_encoder_dispatch_threads
#define xm2v_compute_encoder_end gpud_compute_encoder_end
#define xm2v_blit_encoder_new gpud_blit_encoder_new
#define xm2v_blit_encoder_copy_buffer_to_texture gpud_blit_encoder_copy_buffer_to_texture
#define xm2v_blit_encoder_copy_texture_to_buffer gpud_blit_encoder_copy_texture_to_buffer
#define xm2v_blit_encoder_copy_texture_to_texture gpud_blit_encoder_copy_texture_to_texture
#define xm2v_blit_encoder_generate_mipmaps gpud_blit_encoder_generate_mipmaps
#define xm2v_blit_encoder_end gpud_blit_encoder_end
#define xm2v_argument_encoder_set_texture gpud_argument_encoder_set_texture
#include "server.c"
#undef xm2v_argument_encoder_set_texture
#undef xm2v_blit_encoder_end
#undef xm2v_blit_encoder_generate_mipmaps
#undef xm2v_blit_encoder_copy_texture_to_texture
#undef xm2v_blit_encoder_copy_texture_to_buffer
#undef xm2v_blit_encoder_copy_buffer_to_texture
#undef xm2v_blit_encoder_new
#undef xm2v_compute_encoder_end
#undef xm2v_compute_encoder_dispatch_threads
#undef xm2v_compute_encoder_dispatch_threadgroups
#undef xm2v_compute_encoder_use_texture
#undef xm2v_compute_encoder_set_texture
#undef xm2v_compute_encoder_set_pipeline
#undef xm2v_compute_encoder_new
#undef xm2v_render_encoder_end
#undef xm2v_render_encoder_draw_indexed_primitives
#undef xm2v_render_encoder_draw_primitives
#undef xm2v_render_encoder_set_viewport
#undef xm2v_render_encoder_set_scissor
#undef xm2v_render_encoder_use_texture
#undef xm2v_render_encoder_set_fragment_texture
#undef xm2v_render_encoder_set_vertex_texture
#undef xm2v_render_encoder_set_pipeline
#undef xm2v_render_encoder_new
#undef xm2v_command_buffer_wait_until_completed
#undef xm2v_command_buffer_commit
#undef xm2v_command_buffer_release
#undef xm2v_command_buffer_new
#undef xm2v_texture_get_bytes
#undef xm2v_texture_replace_region
#undef xm2v_texture_release
#undef xm2v_texture_new_view
#undef xm2v_buffer_new_linear_texture
#undef xm2v_buffer_new_texture
#undef xm2v_texture_new
#undef xm2v_compute_pipeline_new_with_linked
#undef xm2v_compute_pipeline_new
#undef xm2v_render_pipeline_new
#undef xm2v_library_new_function_with_descriptor
#undef xm2v_library_new_function_specialized_zero_rest
#undef xm2v_library_new_function_specialized
#undef xm2v_library_new_extern_function
#undef xm2v_library_new_function
#undef xm2v_library_new_with_data
#undef XR_DISPLAY_UPLOAD
#undef XR_DISPLAY_RELEASE
#undef XR_DISPLAY_ACQUIRE
#undef main
#undef xm2v_device_open
#undef pthread_create
#undef send
#undef recv

void bgr_server_config(const char *l, const char *i, const char *c, bool st)
{
	loader = l;
	icd = i;
	if (c)
		cache = c;
	stats = st;
}

void bgr_server_serve(int sock)
{
	fd = sock;
	serve();
}

bool bgr_server_is_wait(void *(*f)(void *))
{
	return f == wait_thread;
}

bool bgr_server_is_pooled(void *(*f)(void *))
{
	return f == wait_thread || f == display_thread || f == readback_thread;
}

bool bgr_server_wait_done(void *arg)
{
	struct wait_job *j = arg;

	return j->cb && xm2v_command_buffer_status(j->cb) >= 4;	/* completed or failed: the wait does not wait */
}
