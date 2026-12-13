# SPDX-License-Identifier: GPL-2.0-only
# fbperf: the hosted macOS's frame rate and input-to-pixel latency, measured from Linux (no dependencies).
CFLAGS ?= -O2 -g
CFLAGS += -std=gnu11 -Wall -Wextra -Wno-unused-parameter
CPPFLAGS += -I../../native/include

all: fbperf vk-probe

fbperf: fbperf.c
	$(CC) $(CPPFLAGS) $(CFLAGS) -o $@ $< $(LDFLAGS) -lm

vk-probe: vk-probe.c
	$(CC) $(CPPFLAGS) $(CFLAGS) -DVK_USE_PLATFORM_WAYLAND_KHR -o $@ $< $(LDFLAGS) -lvulkan

clean:
	rm -f fbperf vk-probe

.PHONY: all clean
