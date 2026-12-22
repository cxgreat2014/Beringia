#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# End-to-end check of the developer tools in a booted macOS run (the app track that follows the T22 image,
# docs/adr/0011-apfs-container-image.md): Command Line Tools (xcode-select's path, clang), git, Homebrew and a small
# `brew install`, xcodebuild when Xcode is installed. With --install it tries to install Command Line Tools through
# softwareupdate and Homebrew by its script when they are missing. It tests the run that is going (the armed one) and
# does not stop it:
#
#   tests/e2e/developer-tools.sh [--install]
#
# Results: <run dir>/devtools/result.txt, one PASS, FAIL or SKIP line per check; exit status 0 only if none failed.
# Needs BERINGIA_SSH_KEY (the .pub beringia demo chrome installed) and BERINGIA_WIN_DIR (scripts/lib/env.sh).
set -uo pipefail
. "$(dirname "$0")/../../scripts/lib/env.sh"
[ "$(id -u)" = 0 ] || die "run as root (wsl -u root)"
install=0
[ "${1:-}" = --install ] && install=1
arm=$BERINGIA_WIN_RUN/armed
[ -f "$arm" ] || die "no run is armed ($arm): boot one first"
rd=$(sed -n 's/^run_dir_wsl=//p' "$arm")
run_id=$(sed -n 's/^run_id=//p' "$arm")
[ -d "$rd" ] || die "no run directory $rd"
out=$rd/devtools
mkdir -p "$out"
: > "$out/result.txt"
fails=0 passes=0 skips=0
res() {
	printf '%-4s %-20s %s\n' "$2" "$1" "$3" | tee -a "$out/result.txt"
	case $2 in FAIL) fails=$((fails + 1)) ;; PASS) passes=$((passes + 1)) ;; SKIP) skips=$((skips + 1)) ;; esac
}
started=$(date -d "$(sed -n 's/^date=//p' "$rd/meta.txt")" +%s 2>/dev/null || date +%s)
lease=$(awk -v t="$started" '$1 - 43200 >= t - 60 { print $3; exit }' "$BERINGIA_STATE/dnsmasq.leases" 2>/dev/null)
[ -n "$lease" ] || die "no DHCP lease for the run in $BERINGIA_STATE/dnsmasq.leases"
mac() {
	timeout "${MAC_TIMEOUT:-3600}" ssh -i "$BERINGIA_SSH_KEY" -o BatchMode=yes -o StrictHostKeyChecking=no \
		-o UserKnownHostsFile=/dev/null -o ConnectTimeout=30 -o LogLevel=ERROR "beringia@$lease" "$@"
}
MAC_TIMEOUT=120 mac true || die "cannot ssh into beringia@$lease"
echo "developer tools: run $run_id at $lease, install=$install, $(date -Is)" | tee -a "$out/result.txt"
# The check lines come back as "@CHECK STATUS NAME DETAIL"; the commands' own output stays in checks.txt.
mac /bin/bash -s "$install" > "$out/checks.txt" 2>&1 <<'R'
install=$1
check() { echo "@CHECK $1 $2 $3"; }
have() { command -v "$1" > /dev/null 2>&1; }
line() { echo; echo "== $*"; }
line "system"; sw_vers 2>&1; uname -m 2>&1
line "disk"; df -h / /System/Volumes/Data 2>&1
line "network"
for u in https://swscan.apple.com https://github.com https://raw.githubusercontent.com; do
	printf '%s ' "$u"; /usr/bin/curl -sS -o /dev/null -w 'http %{http_code} in %{time_total}s\n' --max-time 20 "$u" 2>&1 ||
		echo "failed"
done
if [ "$install" = 1 ] && ! /usr/bin/xcode-select -p > /dev/null 2>&1; then
	# macOS softwareupdate only advertises Command Line Tools when this placeholder file exists.
	echo beringia | sudo -S -p '' /usr/bin/touch /tmp/.com.apple.dt.CommandLineTools.installondemand.in-progress
	line "softwareupdate --list"
	/bin/bash -c 'echo beringia | sudo -S -p "" /usr/sbin/softwareupdate --list' 2>&1 | tail -40
	label=$(/bin/bash -c 'echo beringia | sudo -S -p "" /usr/sbin/softwareupdate --list' 2>/dev/null |
		/usr/bin/awk '/Command Line Tools/ && !/Title:/ { sub(/^.*Label:[[:space:]]*/, ""); sub(/^[^A-Za-z]*/, ""); print; exit }')
	line "install Command Line Tools: ${label:-none found}"
	if [ -n "$label" ]; then
		echo beringia | sudo -S -p '' /usr/sbin/softwareupdate -i "$label" 2>&1 | tail -15
		echo beringia | sudo -S -p '' /usr/bin/xcode-select -s /Library/Developer/CommandLineTools 2>&1
	fi
	echo beringia | sudo -S -p '' /bin/rm -f /tmp/.com.apple.dt.CommandLineTools.installondemand.in-progress
fi
line "Command Line Tools"
p=$(/usr/bin/xcode-select -p 2>&1)
if [ -n "$p" ] && [ -d "$p" ]; then check PASS developer-tools "$p"; else check FAIL developer-tools "xcode-select -p: ${p:-nothing}"; fi
if /usr/bin/clang --version > /dev/null 2>&1; then
	check PASS clang "$(/usr/bin/clang --version 2>&1 | head -1)"
else
	check FAIL clang "no clang"
fi
if /usr/bin/git --version > /dev/null 2>&1; then check PASS git "$(/usr/bin/git --version 2>&1)"; else check FAIL git "no git"; fi
if [ "$install" = 1 ] && ! have brew; then
	line "Homebrew installer"
	echo beringia | sudo -S -p '' -v 2> /dev/null
	if [ "$(uname -m)" = "arm64" ]; then
		/usr/bin/curl -fsSL --max-time 120 https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh -o /tmp/brew-install.sh &&
			CI=1 NONINTERACTIVE=1 /bin/bash /tmp/brew-install.sh </dev/null 2>&1 | tail -25
	else
		# Upstream Homebrew install.sh dropped Intel macOS; install via official untar-anywhere tarball into /usr/local/Homebrew.
		echo beringia | sudo -S -p '' mkdir -p /usr/local/Homebrew /usr/local/bin /usr/local/Cellar /usr/local/Caskroom /usr/local/Frameworks /usr/local/etc /usr/local/include /usr/local/lib /usr/local/opt /usr/local/sbin /usr/local/share /usr/local/var
		echo beringia | sudo -S -p '' chown -R "$(id -un):admin" /usr/local/Homebrew /usr/local/bin /usr/local/Cellar /usr/local/Caskroom /usr/local/Frameworks /usr/local/etc /usr/local/include /usr/local/lib /usr/local/opt /usr/local/sbin /usr/local/share /usr/local/var
		/usr/bin/curl -fsSL --max-time 180 https://github.com/Homebrew/brew/tarball/HEAD | /usr/bin/tar xz --strip-components 1 -C /usr/local/Homebrew
		ln -sf /usr/local/Homebrew/bin/brew /usr/local/bin/brew
	fi
fi
[ -x /usr/local/bin/brew ] && eval "$(/usr/local/bin/brew shellenv)" 2> /dev/null
[ -x /opt/homebrew/bin/brew ] && eval "$(/opt/homebrew/bin/brew shellenv)" 2> /dev/null
line "Homebrew"
if have brew; then check PASS brew "$(brew --version 2>&1 | head -1)"; else check FAIL brew "no brew"; fi
line "brew install jq"
if have brew; then
	# macOS has no timeout(1): perl's alarm ends the install after 900 s (SIGALRM, a failure)
	if HOMEBREW_NO_AUTO_UPDATE=1 /usr/bin/perl -e 'alarm shift; exec @ARGV or die "exec: $!\n"' 900 brew install jq \
		</dev/null > /tmp/brew-jq.log 2>&1; then
		check PASS brew-install "$(brew --version 2>&1 | head -1), jq $(jq --version 2>&1)"
	else
		check FAIL brew-install "brew install jq: $(tail -1 /tmp/brew-jq.log)"
	fi
else
	check SKIP brew-install "no brew"
fi
line "Xcode"
if /usr/bin/xcodebuild -version > /tmp/xcodebuild.log 2>&1; then
	check PASS xcodebuild "$(head -1 /tmp/xcodebuild.log)"
else
	check SKIP xcodebuild "no Xcode (Command Line Tools only)"
fi
R
# shellcheck disable=SC2034	# _ is the @CHECK marker; the rest are status, name, detail
while read -r _ status name detail; do
	res "$name" "$status" "$detail"
done < <(grep '^@CHECK ' "$out/checks.txt")
echo "passed $passes, failed $fails, skipped $skips ($out/result.txt)" | tee -a "$out/result.txt"
exit $((fails > 0))
