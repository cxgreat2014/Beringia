#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# macOS's Setup Assistant walked by a script from inside the distribution, without the window and without the
# keyboard and pointer of the person at the PC: each round reads the hosted macOS's framebuffer (`beringia debug
# fbshot`), finds the words on it (tesseract), and answers the screen by setup-walk-rules.txt through macOS's own
# input device (`beringia input`). Nothing of it reaches Windows, so the window may be minimized or covered and the
# PC used for something else meanwhile. It replaces the walk that screenshotted the window and sent Windows input
# (docs/superpowers/plans/2026-12-18-renderer-death.md, Task 4).
#
#   setup-walk.sh [--name "Ada Tester"] [--password PW] [--transfer new|mac] [--rounds 70] [--done-file PATH]
#                 [--out DIR] [--ocr-only]
#
# --transfer    what is chosen on "Transfer Your Data": new = "Set up as new"; mac = what the screen offers first
#               ("From a Mac, Time Machine or startup disk"), then "Not Now"
# --done-file   the output of `beringia start --json`: the walk ends when it has the desktop phase (exit 0) or a
#               failed state (exit 6); without it the walk ends after --rounds
# --out         where walk.log and shot-NN.png go (default: a new directory under $TMPDIR)
# --ocr-only    read and log every round, act on none
# Exit 0: the desktop phase is reported (or, without --done-file, the rounds are done); 4: a screen with no rule
# that applies, three rounds running; 6: the start failed. The last line is "setup-walk: account NAME", the console
# user's short name (macOS makes it from the full name: "Ada Tester" is adatester).
# Needs tesseract-ocr, and sudo without a password for beringia (as `beringia start` itself does).
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
name="Ada Tester" password=adatest1 transfer=new rounds=70 done_file="" out="" ocr_only=0
while [ $# -gt 0 ]; do
	case "$1" in
	--name) name=$2; shift 2 ;;
	--password) password=$2; shift 2 ;;
	--transfer) transfer=$2; shift 2 ;;
	--rounds) rounds=$2; shift 2 ;;
	--done-file) done_file=$2; shift 2 ;;
	--out) out=$2; shift 2 ;;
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

# The words of a picture with their boxes: line-key, left, top, width, height, word (the apostrophe plain).
words() {
	tesseract "$1" - --psm 11 tsv 2> /dev/null | awk -F'\t' 'NR > 1 && $1 == 5 && $12 != "" && $11 >= 30 {
		gsub(/\xe2\x80\x99/, "\x27", $12); print $3 "." $4 "." $5, $7, $8, $9, $10, $12 }'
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
input() { "${B[@]}" input "$@" > /dev/null 2>> "$log"; }
# A click at a picture's pixel: the pointer there, the button, then the pointer out of the words' way.
click_at() {
	input move "$(awk -v a="$1" -v b="$W" 'BEGIN { printf "%.4f", a / b }')" "$(awk -v a="$2" -v b="$H" 'BEGIN { printf "%.4f", a / b }')"
	sleep 0.4; input click; sleep 0.3; input move 0.97 0.97
}
ended() {
	[ -n "$done_file" ] && [ -f "$done_file" ] || return 1
	if grep -q '"state": *"failed"' "$done_file"; then say "the start failed: $(tail -1 "$done_file" | cut -c1-300)"; finish 6; fi
	grep -q '"phase": *"desktop"' "$done_file"
}
finish() {
	if [ "$1" = 0 ]; then
		say "setup-walk: account $("${B[@]}" exec --wait 15 -u root -n -- /usr/bin/stat -f %Su /dev/console 2> /dev/null | tail -1)"
	fi
	exit "$1"
}

account_done=0 blind=0 norule=0
for ((r = 1; r <= rounds; r++)); do
	if ended; then say "round $r: the desktop phase is reported"; finish 0; fi
	png=$out/shot-$(printf %02d "$r").png
	"${B[@]}" debug fbshot "$png" > /dev/null 2>> "$log" || { say "round $r: no screenshot"; sleep 3; continue; }
	read -r W H < <(size "$png")
	words "$png" > "$out/words.txt"
	text=$(screen "$out/words.txt")
	act="" where=""
	while IFS=$'\t' read -r when action; do
		case "$when" in "" | \#*) continue ;; esac
		[ "$when" = "*" ] || grep -Eq -- "$when" <<< "$text" || continue
		case "$action" in
		new) [ "$transfer" = new ] || continue; where=$(find_phrase "$out/words.txt" "Set up as new"); [ -n "$where" ] || continue ;;
		account) [ "$account_done" = 0 ] || continue; where=$(find_phrase "$out/words.txt" "Full Name"); [ -n "$where" ] || continue ;;
		click\ *) where=$(find_phrase "$out/words.txt" "${action#click }"); [ -n "$where" ] || continue ;;
		esac
		act=$action
		break
	done < "$here/setup-walk-rules.txt"
	if [ -z "$act" ]; then
		if [ -z "$text" ] && [ "$blind" -lt 3 ]; then act="key return"; blind=$((blind + 1)); else norule=$((norule + 1)); fi
	else
		blind=0 norule=0
	fi
	say "round $r: [$(cut -c1-140 <<< "$text")] -> ${act:-no rule} ${where:+at $where}"
	if [ "$norule" -ge 3 ]; then say "no rule applies to this screen, three rounds running: $png"; finish 4; fi
	if [ "$ocr_only" = 1 ] || [ -z "$act" ]; then sleep 3; continue; fi
	case "$act" in
	key\ *) input key "${act#key }" ;;
	new) click_at $where; sleep 1; input key return ;;
	account)
		# the field is right of its label
		set -- $where
		click_at $(($1 + W / 6)) "$2"; sleep 0.5
		input text "$name"; input key tab; input key tab; input text "$password"; input key tab; input text "$password"
		sleep 0.5; input key return; account_done=1 ;;
	click\ *) click_at $where ;;
	esac
	sleep 3
done
if [ -z "$done_file" ]; then finish 0; fi
say "the rounds are over and the desktop phase is not reported"
finish 4
