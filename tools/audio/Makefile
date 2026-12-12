# SPDX-License-Identifier: GPL-2.0-only
# beringia-audiod, the player of the sound macOS plays (README.md). Needs a C compiler, pkg-config and libpulse-dev
# (apt install libpulse-dev pkg-config).
PKG_CONFIG ?= pkg-config
CFLAGS ?= -O2 -g
CFLAGS += -std=gnu11 -Wall -Wextra -Werror
CPPFLAGS += -I../../native/include

all: beringia-audiod

beringia-audiod: beringia-audiod.c ../../native/include/beringia/abi.h
	$(CC) $(CPPFLAGS) $(CFLAGS) $(shell $(PKG_CONFIG) --cflags libpulse-simple) -o $@ beringia-audiod.c $(LDFLAGS) \
		$(shell $(PKG_CONFIG) --libs libpulse-simple)

clean:
	rm -f beringia-audiod

.PHONY: all clean
