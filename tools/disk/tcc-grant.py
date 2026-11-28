#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Grant a TCC service to a program by path in a mounted system image's system TCC database (bring-up probes).

    tcc-grant.py SERVICE CLIENT_PATH MOUNTPOINT      e.g. tcc-grant.py kTCCServiceScreenCapture /usr/local/libexec/beringia/cgprobe /mnt

Writes an "allowed" row (client_type 1 = path, auth_reason 4 = set by the system, no code requirement) into
<mount>/Library/Application Support/com.apple.TCC/TCC.db, which tccd reads for root daemons. Only for probes on a
per-run disk copy (experiment.sh --image-patch); never for a golden image.
"""
import os
import sqlite3
import sys

DB = "Library/Application Support/com.apple.TCC/TCC.db"


def main():
    if len(sys.argv) != 4:
        sys.exit(__doc__.strip().splitlines()[2].strip())
    service, client, mount = sys.argv[1:]
    if not service.startswith("kTCCService") or not client.startswith("/"):
        sys.exit("bad service or client path")
    path = os.path.join(mount, DB)
    if not os.path.isfile(path):
        sys.exit("no system TCC database at %s (has the image booted once?)" % path)
    db = sqlite3.connect(path)
    cols = [r[1] for r in db.execute("PRAGMA table_info(access)")]
    needed = {"service", "client", "client_type", "auth_value", "auth_reason", "auth_version", "flags"}
    if not needed <= set(cols):
        sys.exit("unexpected access table: %s" % cols)
    db.execute("INSERT OR REPLACE INTO access (service, client, client_type, auth_value, auth_reason, auth_version, "
               "csreq, flags) VALUES (?, ?, 1, 2, 4, 1, NULL, 0)", (service, client))
    db.commit()
    n = db.execute("SELECT count(*) FROM access WHERE service = ? AND client = ?", (service, client)).fetchone()[0]
    db.close()
    print("tcc: %s allowed for %s (%d row)" % (service, client, n))


if __name__ == "__main__":
    main()
