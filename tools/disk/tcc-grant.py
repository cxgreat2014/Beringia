#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Grant a TCC service to a program by path in a mounted system image's TCC databases (bring-up probes).

    tcc-grant.py [--user] SERVICE CLIENT_PATH MOUNTPOINT      e.g. tcc-grant.py kTCCServiceScreenCapture /usr/local/libexec/beringia/cgprobe /mnt

Writes an "allowed" row (client_type 1 = path, auth_reason 4 = set by the system, no code requirement) into
<mount>/Library/Application Support/com.apple.TCC/TCC.db, which tccd reads for root daemons, and with --user also
into the GUI user's database (<mount>/Users/beringia/Library/Application Support/com.apple.TCC/TCC.db), which tccd
reads for a user-session (Aqua) client: a ScreenCapture request from an Aqua LaunchAgent is a user-context request.
The golden image carries neither the account nor a user database, so tools/disk/gui-user.py must run first; the user
database is then created from a copy of the system one (same schema). Only for probes on a per-run disk copy
(experiment.sh --image-patch); never for a golden image. The product installer asks for the grant with --request
instead.
"""
import os
import shutil
import sqlite3
import sys

DB = "Library/Application Support/com.apple.TCC/TCC.db"
USER_DB = "Users/beringia/Library/Application Support/com.apple.TCC/TCC.db"
USER_UID, USER_GID = 501, 20


def main():
    argv = sys.argv[1:]
    user = False
    if argv and argv[0] == "--user":
        user = True
        argv = argv[1:]
    if len(argv) != 3:
        sys.exit(__doc__.strip().splitlines()[2].strip())
    service, client, mount = argv
    if not service.startswith("kTCCService") or not client.startswith("/"):
        sys.exit("bad service or client path")
    path = os.path.join(mount, USER_DB if user else DB)
    if user and not os.path.isfile(path):
        system = os.path.join(mount, DB)
        if not os.path.isfile(system):
            sys.exit("no system TCC database at %s to seed the user one from" % system)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        shutil.copyfile(system, path)
        for p in (os.path.dirname(path), path):
            os.chown(p, USER_UID, USER_GID)
        os.chmod(os.path.dirname(path), 0o700)
        os.chmod(path, 0o644)
    if not os.path.isfile(path):
        sys.exit("no TCC database at %s (has the image booted once?)" % path)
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
    print("tcc: %s allowed for %s (%d row, %s database)" % (service, client, n, "user" if user else "system"))


if __name__ == "__main__":
    main()
