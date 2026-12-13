# SPDX-License-Identifier: GPL-2.0-only
# fbperf: the hosted macOS's frame rate and input-to-pixel latency, measured from Linux (no dependencies).
# link-fps: the viewer link's frame and copy rate (present2: the framebuffer is stale, the link is the window's pixels).
CFLAGS ?= -O2 -g
CFLAGS += -std=gnu11 -Wall -Wextra -Wno-unused-parameter
CPPFLAGS += -I../../native/linux/link -I../../native/include

all: fbperf link-fps vk-probe

fbperf: fbperf.c
	$(CC) $(CPPFLAGS) $(CFLAGS) -o $@ $< $(LDFLAGS) -lm

link-fps: link-fps.c ../../native/linux/link/viewer_link.c ../../native/linux/link/viewer_link.h
	$(CC) $(CPPFLAGS) $(CFLAGS) -o $@ link-fps.c ../../native/linux/link/viewer_link.c $(LDFLAGS)

vk-probe: vk-probe.c
	$(CC) $(CPPFLAGS) $(CFLAGS) -DVK_USE_PLATFORM_WAYLAND_KHR -o $@ $< $(LDFLAGS) -lvulkan

clean:
	rm -f fbperf link-fps vk-probe

.PHONY: all clean
