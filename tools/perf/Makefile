# SPDX-License-Identifier: GPL-2.0-only
# fbperf: the hosted macOS's frame rate and input-to-pixel latency, measured from Linux (no dependencies).
# link-fps: the viewer link's frame and copy rate (present2: the framebuffer is stale, the link is the window's pixels).
CFLAGS ?= -O2 -g
CFLAGS += -std=gnu11 -Wall -Wextra -Wno-unused-parameter
CPPFLAGS += -I../../gpu/remote

all: fbperf link-fps

fbperf: fbperf.c
	$(CC) $(CPPFLAGS) $(CFLAGS) -o $@ $< $(LDFLAGS) -lm

link-fps: link-fps.c ../../gpu/remote/viewer_link.c ../../gpu/remote/viewer_link.h
	$(CC) $(CPPFLAGS) $(CFLAGS) -o $@ link-fps.c ../../gpu/remote/viewer_link.c $(LDFLAGS)

clean:
	rm -f fbperf link-fps

.PHONY: all clean
