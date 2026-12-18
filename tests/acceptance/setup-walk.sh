#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# macOS's Setup Assistant walked by a script from inside the distribution, without the window and without the
# keyboard and pointer of the person at the PC: each round reads what macOS shows (the newest frame of beringia-gpud's
# present dump with --frames, else the framebuffer by `beringia debug fbshot`), finds the words on it (tesseract), and
# answers the screen by setup-walk-rules.txt through macOS's own input device (`beringia input`). Nothing of it
# reaches Windows, so the window may be minimized or covered and the PC used for something else meanwhile. It replaces the walk that screenshotted the window and sent Windows input
# (docs/superpowers/plans/2026-12-18-renderer-death.md, Task 4).
#
#   setup-walk.sh [--name "Ada Tester"] [--password PW] [--transfer new|mac] [--rounds 250] [--done-file PATH]
#                 [--frames DIR] [--out DIR] [--ocr-only]
#
# --frames      the directory of beringia-gpud's present dump. With the display on the GPU path (the default) the
#               desktop is not in the framebuffer, so the start that is walked must be made with the dump on, as root:
#                 sudo env PATH="$PATH" BERINGIA_CONFIG=$HOME/.config/beringia/config.toml \
#                   BERINGIA_GPUD_PRESENT_DUMP=DIR BERINGIA_GPUD_PRESENT_DUMP_WINDOW=0-86400000 \
#                   BERINGIA_GPUD_PRESENT_DUMP_EVERY_MS=1500 BERINGIA_GPUD_PRESENT_DUMP_MAX=20000 \
#                   beringia start --json > start.json
#               (crates/gpud/README.md; `beringia start` as a user goes through sudo, which drops these variables)
# --transfer    what is chosen on "Transfer Your Data": new = "Set up as new"; mac = what the screen offers first
#               ("From a Mac, Time Machine or startup disk"), then "Not Now"
# --done-file   the output of `beringia start --json`: the walk ends with exit 6 when it has a failed state, and
#               takes Finder's menu bar for the desktop only once it has the desktop phase
# --out         where walk.log and the framebuffer's shot-NN.png go (default: a new directory under $TMPDIR)
# --ocr-only    read and log every round, act on none
# Exit 0: the screen shows Finder's menu bar (the desktop); 3: the rounds are over before that; 4: a screen with no rule
# that applies for a minute (five after the account form), or nothing to read for two; 5: the desktop is shown but
# macOS did not say who is logged in; 6: the start failed (--done-file); 7: `beringia input` failed. On exit 0 the
# last line is "setup-walk: account NAME", the console user's short name (macOS makes it from the full name: "Ada Tester" is adatester).
# Needs tesseract-ocr, and sudo without a password for beringia (as `beringia start` itself does).
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
name="Ada Tester" password=adatest1 transfer=new rounds=250 done_file="" out="" ocr_only=0 frames=""
while [ $# -gt 0 ]; do
	case "$1" in
	--name) name=$2; shift 2 ;;
	--password) password=$2; shift 2 ;;
	--transfer) transfer=$2; shift 2 ;;
	--rounds) rounds=$2; shift 2 ;;
	--done-file) done_file=$2; shift 2 ;;
	--out) out=$2; shift 2 ;;
	--frames) frames=$2; shift 2 ;;
	--ocr-only) ocr_only=1; shift ;;
	*) echo "setup-walk: no option $1" >&2; exit 2 ;;
	esac
done
case "$transfer" in new | mac) ;; *) echo "setup-walk: --transfer is new or mac" >&2; exit 2 ;; esac
command -v tesseract > /dev/null || { echo "setup-walk: tesseract is not installed (apt install tesseract-ocr)" >&2; exit 2; }
bin=$(command -v beringia) || { echo "setup-walk: no beringia in PATH" >&2; exit 2; }
B=(sudo -n "--preserve-env=BERINGIA_CONFIG,BERINGIA_INSTANCE" "$bin")
[ -n "$out" ] || out=$(mktemp -d "${TMPDIR:-/tmp}/setup-walk-XXXXXX")
mkdir -p "$out"
log=$out/walk.log
say() { echo "$(date +%T) $*" | tee -a "$log"; }

# The words of a picture with their boxes: line-key, left, top, width, height, word (the apostrophe plain, and no
# quotation mark or bar at a word's ends: the reader puts them before grey text).
words() {
	tesseract "$1" - --psm 11 tsv 2> /dev/null | awk -F'\t' 'NR > 1 && $1 == 5 && $12 != "" && $11 >= 30 {
		gsub(/\xe2\x80\x99/, "\x27", $12); gsub(/^(\xe2\x80\x98|\xe2\x80\x9c|[\x27"`|])+/, "", $12); gsub(/(\xe2\x80\x9d|["`|])+$/, "", $12)
		if ($12 != "") print $3 "." $4 "." $5, $7, $8, $9, $10, $12 }'
}
# The lines of a words file joined by " | ".
screen() { awk '{ k = $1; if (k in o) t[k] = t[k] " " $6; else { o[k] = ++n; r[n] = k; t[k] = $6 } }
	END { for (i = 1; i <= n; i++) printf "%s%s", (i > 1 ? " | " : ""), t[r[i]]; print "" }' "$1"; }
# Where a phrase is: the centre of its words, in the line with the fewest words (a button, not a sentence that
# names it), the lowest of those. Prints "X Y" in pixels, or nothing.
find_phrase() {
	awk -v phrase="$2" 'BEGIN { np = split(phrase, p, " ") }
	{ k = $1; n[k]++; i = n[k]; w[k, i] = $6; x0[k, i] = $2; y0[k, i] = $3; x1[k, i] = $2 + $4; y1[k, i] = $3 + $5; if (!(k in seen)) { seen[k] = 1; keys[++nk] = k } }
	END {
		best = ""
		for (a = 1; a <= nk; a++) { k = keys[a]
			for (s = 1; s + np - 1 <= n[k]; s++) {
				ok = 1
				for (j = 1; j <= np; j++) if (w[k, s + j - 1] != p[j]) { ok = 0; break }
				if (!ok) continue
				cx = int((x0[k, s] + x1[k, s + np - 1]) / 2); cy = int((y0[k, s] + y1[k, s]) / 2)
				if (best == "" || n[k] < bn || (n[k] == bn && cy > by)) { best = cx " " cy; bn = n[k]; by = cy }
			}
		}
		if (best != "") print best
	}' "$1"
}
size() { od -An -tu1 -j16 -N8 "$1" | awk '{ print $1 * 16777216 + $2 * 65536 + $3 * 256 + $4, $5 * 16777216 + $6 * 65536 + $7 * 256 + $8 }'; }
input() {
	"${B[@]}" input "$@" > /dev/null 2>> "$log" && return
	say "beringia input $* failed: $(tail -1 "$log" | cut -c1-200)"; finish 7
}
# A click at a picture's pixel: the pointer there, the button, then the pointer out of the words' way.
click_at() {
	input move "$(awk -v a="$1" -v b="$W" 'BEGIN { printf "%.4f", a / b }')" "$(awk -v a="$2" -v b="$H" 'BEGIN { printf "%.4f", a / b }')"
	sleep 0.4; input click; sleep 0.6; away
}
# The pointer out of the words' way (over a button it splits the button's word for the reader). Twice: macOS does not
# always take a move that follows a click at once.
away() { input move 0.96 0.96; sleep 0.2; input move 0.97 0.97; }
# The start's own word, every round: a failed state ends the walk, the desktop phase is remembered.
start_says() {
	[ -n "$done_file" ] && [ -f "$done_file" ] || return 0
	if grep -q '"state": *"failed"' "$done_file"; then say "the start failed: $(tail -1 "$done_file" | cut -c1-300)"; finish 6; fi
	if [ "$desktop_seen" = 0 ] && grep -q '"phase": *"desktop"' "$done_file"; then
		desktop_seen=1; say "round $r: the desktop phase is reported"
	fi
}
finish() {
	if [ "$1" = 0 ]; then
		# asked as the caller, not through sudo: a user's exec goes through the channel's multiplexer, and root's
		# own open of the channel is refused while that runs. Asked again if nothing came back.
		local who="" _
		for _ in 1 2 3 4 5 6 7 8; do
			who=$("$bin" exec --wait 15 -u root -n -- /usr/bin/stat -f %Su /dev/console 2> /dev/null | tail -1)
			[ -z "$who" ] || break
			sleep 3
		done
		[ -n "$who" ] || { say "the desktop is shown, but macOS did not answer who is logged in"; exit 5; }
		say "setup-walk: account $who"
	fi
	exit "$1"
}

account_done=0 blank=0 norule=0 desktop_seen=0 welcome=0 giveup=0
for ((r = 1; r <= rounds; r++)); do
	# the start reports the desktop while Setup Assistant still has screens to answer (the new account's session is
	# up behind them): the walk ends when Finder's menu bar is what the screen shows
	start_says
	if [ -n "$frames" ]; then
		png=$(find "$frames" -maxdepth 1 -name 'present-*.png' | sort | tail -1)
		[ -n "$png" ] || { say "round $r: no frame in $frames yet"; sleep 3; continue; }
	else
		png=$out/shot-$(printf %02d "$r").png
		"${B[@]}" debug fbshot "$png" > /dev/null 2>> "$log" || { say "round $r: no screenshot"; sleep 3; continue; }
	fi
	read -r W H < <(size "$png")
	words "$png" > "$out/words.txt"
	text=$(screen "$out/words.txt")
	if grep -Eq 'Finder .*File .*Edit' <<< "$text" && { [ -z "$done_file" ] || [ "$desktop_seen" = 1 ]; }; then
		say "round $r: $(basename "$png") Finder's menu bar: the desktop"; finish 0
	fi
	act="" where=""
	while IFS=$'\t' read -r when action; do
		case "$when" in "" | \#*) continue ;; esac
		[ "$when" = "*" ] || grep -Eq -- "$when" <<< "$text" || continue
		case "$action" in
		new) [ "$transfer" = new ] || continue; where=$(find_phrase "$out/words.txt" "Set up as new"); [ -n "$where" ] || continue ;;
		account) [ "$account_done" = 0 ] || continue; where=$(find_phrase "$out/words.txt" "Account Name"); [ -n "$where" ] || continue ;;
		click\ *) where=$(find_phrase "$out/words.txt" "${action#click }"); [ -n "$where" ] || continue ;;
		esac
		act=$action
		break
	done < "$here/setup-walk-rules.txt"
	if [ -z "$act" ] && [ -n "$text" ] && [ "$(wc -l < "$out/words.txt")" -le 2 ] && [[ "$text" != *" | "* ]] &&
		[ "$account_done" = 0 ] && [ "$welcome" -lt 12 ]; then
		# one short line and nothing else: the welcome screen's button, in whichever language it shows this second.
		# Twelve times at most, and not after the account form: another screen that reads so is a screen with no rule.
		act="click $text" where=$(find_phrase "$out/words.txt" "$text") welcome=$((welcome + 1))
	fi
	if [ -z "$act" ]; then
		# nothing to read: macOS is between screens (or still coming up); wait, for two minutes at most
		if [ -z "$text" ]; then blank=$((blank + 1)); [ "$blank" -lt 40 ] || giveup=1; else norule=$((norule + 1)); fi
	else
		blank=0 norule=0
	fi
	say "round $r: $(basename "$png") [$(cut -c1-140 <<< "$text")] -> ${act:-no rule} ${where:+at $where}"
	# a screen between two others shows its buttons grey for some seconds: a minute without a rule before giving up
	# and macOS takes minutes over "Creating account..." and the first login behind it
	if [ "$giveup" = 1 ] || [ "$norule" -ge $((account_done ? 100 : 20)) ]; then say "no rule applies to this screen for a minute (five after the account form), or nothing to read for two: $png"; finish 4; fi
	if [ "$ocr_only" = 1 ]; then sleep 3; continue; fi
	if [ -z "$act" ]; then away; sleep 3; continue; fi
	case "$act" in
	key\ *) input key "${act#key }" ;;
	new)
		# the choice, then the screen's Continue: Return does not press it here (the keyboard is on the list of
		# choices; seen 2026-12-18 on a first boot of 26.5.1, where Return left the screen as it was for 20 rounds)
		click_at $where; sleep 1
		where=$(find_phrase "$out/words.txt" "Continue")
		if [ -n "$where" ]; then click_at $where; else input key return; fi ;;
	account)
		# "Account Name" is the second field's own grey text; the full name's field is the row above it (34 of a
		# screen 800 high), and its grey text is not there to read once the field has the keyboard
		set -- $where
		click_at "$1" $(($2 - H * 34 / 800)); sleep 0.5
		input text "$name"; input key tab; input key tab; input text "$password"; input key tab; input text "$password"
		sleep 0.5; input key return; account_done=1 ;;
	click\ *) click_at $where ;;
	esac
	sleep 3
done
say "the rounds are over and the screen never showed Finder's menu bar"
finish 3
