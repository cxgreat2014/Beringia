#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Make the hosted macOS's local user and automatic login, in a mounted system image (run as root).

    gui-user.py [NAME PASSWORD UID] MOUNTPOINT

From xnulinux's tools/hosted/gui-user.py (github.com/AFK-surf/xnulinux at dc8b093, GPL-2.0-only), changed in how it is
called: the mount point comes last (experiment.sh --image-patch appends it) and is the user-data root. The user template
and SystemVersion.plist are the System volume's: under the mount point on a single-volume image, under
BERINGIA_SYSTEM_ROOT (the golden image's System volume, read-only) when the mount point is a container's Data volume
(scripts/run/experiment.sh, tools/disk/container-mount.sh). Nothing comes from the host: one local administrator (default
beringia / beringia, uid 501, a test account like xnulinux's xnu / xnulinux; pass NAME PASSWORD UID for another) with the
password as opendirectoryd keeps it (SALTED-SHA512-PBKDF2), member of admin and staff, a home from the system's own
template, automatic login (loginwindow's autoLoginUser plus /etc/kcpassword), Setup Assistant marked done for the
system and the user, and the user's own preferences for a hosted machine (WebKit's GPU process, the wheel's direction).
"""
import hashlib, os, plistlib, subprocess, sys, uuid

if len(sys.argv) not in (2, 5):
    sys.exit("usage: gui-user.py [NAME PASSWORD UID] MOUNTPOINT")
root = sys.argv[-1]
# BERINGIA_SYSTEM_ROOT: a read-only view of the System volume, when ROOT is a container's Data volume
# (scripts/run/experiment.sh, tools/disk/container-mount.sh)
template = os.path.join(os.environ.get('BERINGIA_SYSTEM_ROOT') or root, 'System/Library/User Template')
name = sys.argv[1] if len(sys.argv) == 5 else 'beringia'
pw = sys.argv[2] if len(sys.argv) == 5 else 'beringia'
uid = int(sys.argv[3]) if len(sys.argv) == 5 else 501
if not os.path.isdir(template):
    sys.exit("no user template at %s" % template)
D = root + '/private/var/db/dslocal/nodes/Default'


def dump(path, value, mode=0o600):
    with open(path, 'wb') as f:
        plistlib.dump(value, f, fmt=plistlib.FMT_BINARY)
    os.chmod(path, mode)


salt, iters = os.urandom(32), 45000
shadow = plistlib.dumps({'SALTED-SHA512-PBKDF2': {'entropy': hashlib.pbkdf2_hmac('sha512', pw.encode(), salt, iters, 128),
                                                  'iterations': iters, 'salt': salt}}, fmt=plistlib.FMT_BINARY)
guid = str(uuid.uuid5(uuid.NAMESPACE_DNS, 'beringia.user.' + name)).upper()
dump(D + '/users/%s.plist' % name, {
    'name': [name], 'uid': [str(uid)], 'gid': ['20'], 'home': ['/Users/' + name], 'shell': ['/bin/zsh'], 'realname': [name],
    'generateduid': [guid], 'passwd': ['********'], 'authentication_authority': [';ShadowHash;HASHLIST:<SALTED-SHA512-PBKDF2>'],
    'ShadowHashData': [shadow]})


def member(group, gid, gguid):
    p = D + '/groups/%s.plist' % group
    g = plistlib.load(open(p, 'rb')) if os.path.exists(p) else {'name': [group], 'gid': [str(gid)], 'generateduid': [gguid]}
    g['users'] = sorted(set(g.get('users', [])) | {name})
    g['groupmembers'] = sorted(set(g.get('groupmembers', [])) | {guid})
    dump(p, g)


member('admin', 80, 'ABCDEFAB-CDEF-ABCD-EFAB-CDEF00000050')
member('staff', 20, 'ABCDEFAB-CDEF-ABCD-EFAB-CDEF00000014')
# automatic login: the user from loginwindow's preferences, the password from /etc/kcpassword (XORed with loginwindow's
# fixed key, padded with NULs to a multiple of 12 bytes)
key = bytes([0x7D, 0x89, 0x52, 0x23, 0xD2, 0xBC, 0xDD, 0xEA, 0xA3, 0xB9, 0x1F])
b = pw.encode() + b'\0'
b += b'\0' * (-len(b) % 12)
os.makedirs(root + '/private/etc', exist_ok=True)
with open(root + '/private/etc/kcpassword', 'wb') as f:
    f.write(bytes(c ^ key[i % len(key)] for i, c in enumerate(b)))
os.chmod(root + '/private/etc/kcpassword', 0o600)
lp = root + '/Library/Preferences/com.apple.loginwindow.plist'
lw = plistlib.load(open(lp, 'rb')) if os.path.exists(lp) else {}
lw.update({'autoLoginUser': name, 'autoLoginUserUID': uid, 'GuestEnabled': False})
dump(lp, lw, 0o644)
open(root + '/private/var/db/.AppleSetupDone', 'w').close()
# the home from the system's user template, the user's own Setup Assistant panes marked seen
home = root + '/Users/' + name
if not os.path.isdir(home):
    os.makedirs(home)
    for sub in ('Non_localized', 'English.lproj'):
        if os.path.isdir(os.path.join(template, sub)):
            subprocess.run(['cp', '-a', os.path.join(template, sub) + '/.', home + '/'], check=False)
os.makedirs(home + '/Library/Preferences', exist_ok=True)
seen = {k: True for k in ['DidSeeCloudSetup', 'DidSeePrivacy', 'DidSeeSiriSetup', 'DidSeeTouchIDSetup', 'DidSeeScreenTime',
        'DidSeeAppearanceSetup', 'DidSeeAccessibility', 'DidSeeActivationLock', 'DidSeeTermsOfAddress', 'DidSeeIntelligence',
        'DidSeeApplePaySetup', 'DidSeeAvatarSetup', 'DidSeeiCloudLoginForStorageServices', 'DidSeeSyncSetup',
        'DidSeeSyncSetup2', 'DidSeeTrueTonePrivacy', 'DidSeeWalletSetup', 'SkipFirstLoginOptimization']}
# Setup Assistant compares these with the running system: a version or build it has not seen yet (or none) starts
# MiniBuddy at login (the upgrade panes), and loginwindow holds the Dock and Finder until it ends. They are the system's own,
# from the System volume's SystemVersion.plist next to the template.
sv = plistlib.load(open(os.path.join(os.path.dirname(template.rstrip('/')), 'CoreServices', 'SystemVersion.plist'), 'rb'))
ver, build = sv['ProductVersion'], sv['ProductBuildVersion']
seen.update({k: ver for k in ['LastSeenCloudProductVersion', 'LastSeenDiagnosticsProductVersion', 'LastSeenSiriProductVersion',
             'LastSeenGlassTintUpsellProductVersion', 'LastSeenIntelligenceProductVersion', 'LastSeenSyncProductVersion',
             'LastSeeniCloudStorageServicesProductVersion', 'LastSeenAgeRangeSelectionProductVersion',
             'LastPreLoginTasksPerformedVersion', 'PreviousSystemVersion', 'InitialSetupProductVersion',
             'LastLaunchedMiniBuddyForStorageServicesVersion']})
seen.update({k: build for k in ['LastSeenBuddyBuildVersion', 'LastPreLoginTasksPerformedBuild', 'PreviousBuildVersion',
             'InitialSetupBuildVersion']})
seen.update({'MiniBuddyLaunchReason': 0, 'MiniBuddyShouldLaunchToResumeSetup': False, 'LastPrivacyBundleVersion': '2',
             'selectedFDEEscrowType': 'DeclinedFDE', 'InitialAccountOnMac': False})
dump(home + '/Library/Preferences/com.apple.SetupAssistant.plist', seen, 0o644)
# No MiniBuddy (the first-login Setup Assistant) for this user, set up already: an account made outside Setup Assistant
# gets MiniBuddyLaunch at its first login unless its loginwindow preferences say otherwise, and with it loginwindow stores
# a MiniBuddy keychain item through LocalAuthentication, which does not return here (the session never gets to the Dock).
lwp = home + '/Library/Preferences/com.apple.loginwindow.plist'
ulw = plistlib.load(open(lwp, 'rb')) if os.path.exists(lwp) else {}
ulw['MiniBuddyLaunch'] = False
dump(lwp, ulw, 0o600)
# ... and the skip-buddy cookie, which tells Setup Assistant's per-user agents the account needs no setup at all (UserAccountUpdater's
# MiniBuddy launcher otherwise writes MiniBuddyLaunch at the first login, over the value above).
open(home + '/.skipbuddy', 'w').close()
# WebKit draws pages in its GPU process (as on a Mac with Apple silicon) rather than in the web content process: it
# would not for the CPU Metal device, and the web content sandbox does not let that process make IOSurfaces.
# The wheel's classic direction (com.apple.swipescrolldirection false, macOS's "natural scrolling" off): the wheel comes
# from a PC's mouse or touchpad through the viewer (BeringiaInput), and turned towards the user it should move the page
# down as it does on Windows and Linux. It is the account's own setting, so it is made with the account, in the home's
# global preferences after the template's copies (English.lproj brings its own .GlobalPreferences.plist, run
# 20261201-103204): not in the user template, which is a container's read-only System volume.
gp = home + '/Library/Preferences/.GlobalPreferences.plist'
g = plistlib.load(open(gp, 'rb')) if os.path.exists(gp) else {}
g['WebKit2GPUProcessForDOMRendering'] = True
g['com.apple.swipescrolldirection'] = False
dump(gp, g, 0o600)
subprocess.run(['chown', '-R', '%d:20' % uid, home], check=True)
os.chmod(home, 0o755)
print('gui-user: %s (%d), admin, automatic login, home from the template, classic scroll direction' % (name, uid))
