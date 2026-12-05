# SPDX-License-Identifier: GPL-2.0-only
# The native framebuffer viewer (a Wayland client) and its test-pattern generator.
# Needs a C compiler, pkg-config, libwayland-dev and wayland-protocols (apt install libwayland-dev wayland-protocols
# pkg-config). The xdg-shell glue is generated here from wayland-protocols' XML with wayland-scanner.
PKG_CONFIG ?= pkg-config
CFLAGS ?= -O2 -g
CFLAGS += -std=gnu11 -Wall -Wextra -Wno-unused-parameter
CPPFLAGS += -I../../gpu/remote	# viewer_link.h: the daemon's frame handoff (ADR 0008 stage 3)
PROTOCOLS := $(shell $(PKG_CONFIG) --variable=pkgdatadir wayland-protocols)
SCANNER := $(or $(shell $(PKG_CONFIG) --variable=wayland_scanner wayland-scanner),wayland-scanner)
XDG_SHELL := $(PROTOCOLS)/stable/xdg-shell/xdg-shell.xml

all: beringia-viewer fbgen

xdg-shell-client.h: $(XDG_SHELL)
	$(SCANNER) client-header $< $@

xdg-shell.c: $(XDG_SHELL)
	$(SCANNER) private-code $< $@

beringia-viewer: viewer.c viewer-dump.c viewer-dump.h xdg-shell.c xdg-shell-client.h ../../gpu/remote/viewer_link.c ../../gpu/remote/viewer_link.h
	$(CC) $(CPPFLAGS) $(CFLAGS) $(shell $(PKG_CONFIG) --cflags wayland-client) -o $@ viewer.c viewer-dump.c xdg-shell.c \
		../../gpu/remote/viewer_link.c $(LDFLAGS) $(shell $(PKG_CONFIG) --libs wayland-client)

fbgen: fbgen.c
	$(CC) $(CPPFLAGS) $(CFLAGS) -o $@ $< $(LDFLAGS)

clean:
	rm -f beringia-viewer fbgen xdg-shell.c xdg-shell-client.h

.PHONY: all clean
