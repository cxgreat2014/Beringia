#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Turn on Remote Login (sshd) in a mounted macOS system image, optionally with a public key for a user (run as root).

    remote-login.py [--key PUBKEY] [--user NAME] MOUNTPOINT

- sshd: macOS's /System/Library/LaunchDaemons/ssh.plist (com.openssh.sshd, socket-activated on port 22 through
  sshd-keygen-wrapper, which makes the host keys at the first connection) says Disabled; System Settings' Remote Login
  enables it with an override in launchd's disabled.plist, written here the same way (tools/disk/launchd-disabled.py).
- --key PUBKEY: the public key file's keys are added to NAME's ~/.ssh/authorized_keys (default NAME: beringia, the
  account of tools/disk/gui-user.py, which must have run first: the account and its home come from it). The key is
  read from wherever the caller keeps it, never from the repository. A file that holds a private key is refused.
- NAME is added to com.apple.access_ssh, the group pam_sacl checks for sshd ("Allow access for: Only these users").
  In the 25A353 image that group nests admin, which gui-user.py's account is in already; being a member directly does
  not depend on opendirectoryd resolving the nesting.

Password logins work too (the account's password, beringia for gui-user.py's default): sshd's defaults are kept.
Reach the machine at its DHCP address on beringia0 (tools/net/beringia-net.sh, /run/beringia/dnsmasq.leases).
"""
import importlib.util
import os
import plistlib
import sys

KEY_TYPES = ("ssh-ed25519", "ssh-rsa", "ecdsa-sha2-", "sk-ssh-ed25519@openssh.com", "sk-ecdsa-sha2-")


def load_launchd_disabled():
    here = os.path.dirname(os.path.abspath(__file__))
    spec = importlib.util.spec_from_file_location("launchd_disabled", os.path.join(here, "launchd-disabled.py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def public_keys(path):
    with open(path, "rb") as f:
        raw = f.read(65536)
    if b"PRIVATE KEY" in raw:
        sys.exit("remote-login: %s holds a private key; give the .pub file" % path)
    try:
        lines = [l.strip() for l in raw.decode("ascii").splitlines() if l.strip() and not l.startswith("#")]
    except UnicodeDecodeError:
        sys.exit("remote-login: %s is not an OpenSSH public key file" % path)
    if not lines or not all(l.split()[0].startswith(KEY_TYPES) for l in lines):
        sys.exit("remote-login: %s is not an OpenSSH public key file" % path)
    return lines


def load(path):
    raw = open(path, "rb").read()
    return plistlib.loads(raw), plistlib.FMT_BINARY if raw.startswith(b"bplist") else plistlib.FMT_XML


def main(argv):
    key, name = None, "beringia"
    while argv and argv[0].startswith("--"):
        if argv[0] == "--key" and len(argv) > 1:
            key, argv = argv[1], argv[2:]
        elif argv[0] == "--user" and len(argv) > 1:
            name, argv = argv[1], argv[2:]
        else:
            break
    if len(argv) != 1:
        sys.exit("usage: remote-login.py [--key PUBKEY] [--user NAME] MOUNTPOINT")
    root = argv[0]
    if not os.path.isdir(os.path.join(root, "System/Library")):
        sys.exit("%s does not look like a mounted system volume" % root)

    load_launchd_disabled().update(root, ["com.openssh.sshd"], False)
    done = ["sshd enabled"]

    nodes = os.path.join(root, "private/var/db/dslocal/nodes/Default")
    upath = os.path.join(nodes, "users", name + ".plist")
    if not os.path.exists(upath):
        if key:
            sys.exit("remote-login: no account %s in the image (tools/disk/gui-user.py first)" % name)
        print("remote-login: " + ", ".join(done))
        return
    user, _ = load(upath)
    uid, gid, guid = int(user["uid"][0]), int(user["gid"][0]), user["generateduid"][0]

    gpath = os.path.join(nodes, "groups", "com.apple.access_ssh.plist")
    if os.path.exists(gpath):
        group, fmt = load(gpath)
        group["users"] = sorted(set(group.get("users", [])) | {name})
        group["groupmembers"] = sorted(set(group.get("groupmembers", [])) | {guid})
        with open(gpath, "wb") as f:
            plistlib.dump(group, f, fmt=fmt)
        os.chmod(gpath, 0o600)
        done.append("%s in com.apple.access_ssh" % name)

    if key:
        home = os.path.join(root, user["home"][0].lstrip("/"))
        if not os.path.isdir(home):
            sys.exit("remote-login: no home %s (tools/disk/gui-user.py first)" % home)
        ssh = os.path.join(home, ".ssh")
        os.makedirs(ssh, exist_ok=True)
        auth = os.path.join(ssh, "authorized_keys")
        have = open(auth).read().splitlines() if os.path.exists(auth) else []
        new = [k for k in public_keys(key) if k not in have]
        with open(auth, "w") as f:
            f.write("".join(l + "\n" for l in have + new))
        # sshd's StrictModes: the user owns ~/.ssh and the file, and nobody else may write them
        for p, mode in ((ssh, 0o700), (auth, 0o600)):
            os.chown(p, uid, gid)
            os.chmod(p, mode)
        done.append("%d key(s) for %s" % (len(new), name))
    print("remote-login: " + ", ".join(done))


if __name__ == "__main__":
    main(sys.argv[1:])
