# SPDX-License-Identifier: GPL-2.0-only
# fbperf: the hosted macOS's frame rate and input-to-pixel latency, measured from Linux (no dependencies).
CFLAGS ?= -O2 -g
CFLAGS += -std=gnu11 -Wall -Wextra -Wno-unused-parameter

all: fbperf

fbperf: fbperf.c
	$(CC) $(CPPFLAGS) $(CFLAGS) -o $@ $< $(LDFLAGS) -lm

clean:
	rm -f fbperf

.PHONY: all clean
