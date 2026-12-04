#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# High-refresh A/B only: force client.c's whole-texture readback path instead of changed-page fingerprints.
# client.c checks this file periodically, so a run can compare the two paths without replacing its binaries.
/usr/bin/touch /var/tmp/xm2v-read-whole
