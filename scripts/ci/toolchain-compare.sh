#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-only
# The no-Python install plan's Tasks 5, 6 (without a boot) and 7
# (docs/superpowers/plans/2026-12-15-no-python-install.md), for .github/workflows/toolchain-compare.yml: on a clean
# Ubuntu, one side (BEFORE: the reference ref, whose Darwin tools are DroidVM's darwin-tool.py; AFTER: the ref under
# test) builds `beringia`, runs `beringia toolchain setup`, imports the KDK, prepares XNU, builds its fakeroot and
# kernel and the kexts, each under strace (execve only), and keeps text records; `compare` puts the two sides'
# records side by side.
#
#   scripts/ci/toolchain-compare.sh free-disk
#   scripts/ci/toolchain-compare.sh pins                       the pinned downloads, one per line:
#                                                              NAME FILE DEST SIZE SHA256 URL
#   scripts/ci/toolchain-compare.sh fetch PINS DIR             each into DIR/FILE, its size and sha256 checked
#   scripts/ci/toolchain-compare.sh side SIDE SRC BASE DL OUT  one side, its checkout at SRC, its work under BASE,
#                                                              the downloads in DL, the records into OUT
#   scripts/ci/toolchain-compare.sh compare BEFORE AFTER OUT   the two sides' records -> OUT/comparison.txt
#
# DEST says where the toolchain looks for a download: dv:PATH under BERINGIA_DROIDVM, tc:PATH under
# BERINGIA_TOOLCHAIN, - for none (the KDK, given to `beringia setup --only kdk.import`). A side puts the downloads
# there (hard links) before setup, so a rerun downloads nothing, unless TC_FRESH=1: then the toolchain downloads the
# SDK, the CommandLineTools package (and on AFTER the pinned aria2c) itself.
#
# OUT holds text only: logs, strace's execve records (xz), listings and sha256s. Nothing of Apple's (the SDK, the
# package, the KDK, the kernel and kexts built from them) is ever written there.
set -euo pipefail
cd "$(dirname "$0")/../.."
CI=$PWD

die() { echo "error: $*" >&2; exit 1; }

free_disk() {
	df -h /
	sudo rm -rf /usr/share/dotnet /usr/local/lib/android /opt/ghc /opt/hostedtoolcache/CodeQL
	df -h
}

# NAME of rules.rs's PINS
pin() { grep -oP "\(\"$1\", \"\K[^\"]+" "$CI/crates/core/src/rules.rs"; }
# a constant of rules.rs (its value may be on the next line; a number without its _)
const() { sed -n "/pub const $1:/{/;\$/!N;p}" "$CI/crates/core/src/rules.rs" | tr -d '\n' | sed -E 's/.*= *"?([^";]*)"?;.*/\1/; /^[0-9_]+$/s/_//g'; }

pins() {
	local git commit tmp kdk
	git=$(pin DROIDVM_GIT) commit=$(pin DROIDVM_COMMIT)
	tmp=$(mktemp -d)
	git clone -q --filter=blob:none --no-checkout "$git" "$tmp/dvm"
	local lock sources
	lock=$(git -C "$tmp/dvm" show "$commit:configs/env.lock.json")
	sources=$(git -C "$tmp/dvm" show "$commit:compat/xnu-linux/linux/appleclang-sources.json")
	rm -rf "$tmp"
	jq -r '.downloads["macosx-sdk"] | "sdk \(.to | split("/") | last) dv:\(.to) - \(.sha256) \(.url)"' <<< "$lock"
	jq -r '.apple | "clt \(.file) dv:toolchains/linux/appleclang/\(.file) \(.size) \(.sha256) \(.url)"' <<< "$sources"
	jq -r '.darling | "darling \(.file) dv:toolchains/linux/appleclang/\(.file) \(.size) \(.sha256) \(.url)"' <<< "$sources"
	local url
	url=$(const ARIA2C_URL)
	echo "aria2c ${url##*/} tc:aria2/${url##*/} $(const ARIA2C_SIZE) $(const ARIA2C_SHA256) $url"
	kdk=$(sed -n '/^pub fn kdk()/,/^}/p' "$CI/crates/app/src/manifest.rs")
	url=$(grep -oP '"\Khttps://[^"]+' <<< "$kdk")
	echo "kdk ${url##*/} - $(grep -oP 'size: \K[0-9_]+' <<< "$kdk" | tr -d _) $(grep -oP '"sha256:\K[0-9a-f]+' <<< "$kdk") $url"
}

# whether FILE has SIZE (- for any) and SHA256
checked() { [ -f "$1" ] && { [ "$2" = - ] || [ "$(stat -c %s "$1")" = "$2" ]; } && [ "$(sha256sum < "$1" | cut -d' ' -f1)" = "$3" ]; }

fetch() {
	local pins=$1 dir=$2 name file dest size sha url
	mkdir -p "$dir"
	while read -r name file dest size sha url; do
		if checked "$dir/$file" "$size" "$sha"; then echo "$name: have $file"; continue; fi
		echo "$name: $url"
		curl -fL --retry 5 --retry-all-errors -sS -o "$dir/$file.part" "$url"
		checked "$dir/$file.part" "$size" "$sha" || die "$name: $url is not the pinned file (size $size, sha256 $sha)"
		mv "$dir/$file.part" "$dir/$file"
	done < "$pins"
	ls -l "$dir"
}

# --- one side ---

# strace's execve records of a command (seccomp-bpf: only execve stops the traced processes, the build runs at speed)
traced() { local name=$1; shift; strace -f -qq -s 65536 --seccomp-bpf -e trace=execve -o "$OUT/strace/$name" "$@"; }

# stage NAME CMD...: CMD's output into logs/NAME.log, its exit status and time into stages.txt; the log's tail into
# the job's log when it fails
stage() {
	local name=$1 t0=$SECONDS rc=0
	shift
	echo "::group::$name"
	"$@" > "$OUT/logs/$name.log" 2>&1 || rc=$?
	tail -n 15 "$OUT/logs/$name.log"
	echo "::endgroup::"
	[ "$rc" = 0 ] || { echo "::error title=$SIDE $name::exit $rc"; tail -n 60 "$OUT/logs/$name.log"; }
	printf '%s %s %s\n' "$name" "$rc" "$((SECONDS - t0))" >> "$OUT/stages.txt"
	return "$rc"
}

# a variable as the side's beringia has it
setting() { (eval "$("$B" env --shell)" && printf '%s' "${!1}"); }

seed() {
	local name file dest size sha url to
	while read -r name file dest size sha url; do
		case $SIDE:$name in after:darling | before:aria2c | *:kdk) continue ;; esac
		case $dest in
		dv:*) to=$DV/${dest#dv:} ;;
		tc:*) to=$TC/${dest#tc:} ;;
		*) continue ;;
		esac
		[ -f "$DL/$file" ] || { echo "no $file in the downloads"; continue; }
		mkdir -p "$(dirname "$to")"
		ln -f "$DL/$file" "$to" 2> /dev/null || cp "$DL/$file" "$to"
		echo "seeded $to"
	done < "$OUT/pins.txt"
}

# the records of a side's binary: sha256, llvm-size -m, each section's size and sha256 (none for zero fill), the
# kernel's version string
binary() {
	local f=$1 llvm=$2
	echo "== ${f#"$BASE"/}"
	if [ ! -f "$f" ]; then echo "missing"; return; fi
	echo "sha256 $(sha256sum < "$f" | cut -d' ' -f1)"
	"$llvm/llvm-objdump" --macho --private-headers "$f" 2> /dev/null | sed -n 's/^ *uuid /uuid /p' || true
	"$llvm/llvm-size" -m "$f" 2> /dev/null | sed 's/^/size /' || echo "size: llvm-size failed"
	"$llvm/llvm-readobj" --sections "$f" 2> /dev/null | gawk '
		/^ *Name: /    { name = $2 }
		/^ *Segment: / { seg = $2 }
		/^ *Size: /    { size = strtonum($2) }
		/^ *Offset: /  { off = $2 }
		/^ *Type: /    { type = $2 }
		/^ *}/ && name != "" { print seg "," name, size, off, type; name = "" }' |
		while read -r sect size off type; do
			if [ "$type" = ZeroFill ] || [ "$off" = 0 ]; then
				echo "section $sect $size -"
			else
				echo "section $sect $size $(tail -c +"$((off + 1))" "$f" | head -c "$size" | sha256sum | cut -d' ' -f1)"
			fi
		done
	strings -a "$f" | grep -m3 -E '^Darwin Kernel Version|^@\(#\)VERSION' | sed 's/^/version /' || true
	# what is outside the sections: the load commands (less LC_UUID) and the symbol table with the debug map's
	# object file times (N_OSO's value: the .o's mtime) as 0, and how many such times there are
	echo "loadcommands $("$llvm/llvm-objdump" --macho --private-headers "$f" 2> /dev/null | grep -v '^ *uuid ' | sha256sum | cut -d' ' -f1)"
	echo "symtab $("$llvm/llvm-nm" -ap "$f" 2> /dev/null | sed -E 's/^[0-9a-f]+( - [0-9a-f]+ [0-9a-f]+ +OSO )/0\1/' | sha256sum | cut -d' ' -f1)"
	echo "oso $("$llvm/llvm-nm" -ap "$f" 2> /dev/null | grep -c ' OSO ') entries, $("$llvm/llvm-nm" -ap "$f" 2> /dev/null | awk '/ OSO / { print $1 }' | sort -u | wc -l) distinct times"
}

side() {
	SIDE=$1 SRC=$2 BASE=$3 DL=$4 OUT=$5
	mkdir -p "$OUT/strace" "$OUT/logs" "$BASE"
	: > "$OUT/stages.txt"
	export BERINGIA_ROOT=$SRC BERINGIA_WORK=$BASE/work BERINGIA_BUILD=$BASE/build BERINGIA_LOCAL_ENV=
	{
		echo "side $SIDE"
		echo "ref $(git -C "$SRC" rev-parse HEAD)"
		echo "base $BASE"
		echo "src $SRC"
	} > "$OUT/meta.txt"
	pins > "$OUT/pins.txt"

	# LLVM 21 (apt.llvm.org, as build.yml), strace; the toolchain's own packages come from its deps step
	stage host bash -c '
		curl -fsSL https://apt.llvm.org/llvm.sh -o "$RUNNER_TEMP/llvm.sh"
		sudo bash "$RUNNER_TEMP/llvm.sh" 21
		sudo apt-get install -y strace
		command -v 7z || sudo apt-get install -y 7zip'
	stage cargo bash -c "cd '$SRC' && cargo build --release --locked -p beringia"
	B=$SRC/target/release/beringia
	export BERINGIA_CLI=$B
	"$B" env --shell > "$OUT/env.txt"
	DV=$(setting BERINGIA_DROIDVM) TC=$(setting BERINGIA_TOOLCHAIN)
	local llvm kdk
	llvm=$(setting LLVM_BIN) kdk=$(setting BERINGIA_KDK)
	stage deps env BERINGIA_INSTALL=1 "$B" toolchain setup deps || true
	{
		echo "runner $(uname -srm), $(nproc) CPUs, $(free -g | awk '/^Mem:/ { print $2 }') GiB"
		"$llvm/clang" --version | head -1
		strace -V | head -1
		python3 --version
		echo "git $(git --version)"
	} > "$OUT/tools.txt" 2>&1

	if [ "${TC_FRESH:-}" != 1 ]; then
		# the clone the droidvm step makes (git clone -q URL DIR), so the downloads can be put into it
		[ -d "$DV/.git" ] || git clone -q "$(setting DROIDVM_GIT)" "$DV"
		seed > "$OUT/logs/seed.log" 2>&1
	fi
	local ok=1
	stage setup traced setup "$B" toolchain setup || ok=0
	echo "setup=$([ "$ok" = 1 ] && echo ok || echo failed)" >> "${GITHUB_OUTPUT:-/dev/null}"
	local kdkfile
	kdkfile=$DL/$(awk '$1 == "kdk" { print $2 }' "$OUT/pins.txt")
	stage kdk traced kdk "$B" setup --only kdk.import --kdk-file "$kdkfile" || true
	if [ "$ok" = 1 ]; then
		stage prepare traced prepare "$B" xnu prepare &&
			stage fakeroot traced fakeroot "$B" xnu fakeroot &&
			stage xnu traced xnu "$B" xnu build || true
		local k n
		for k in "$SRC"/native/macos/kexts/*/build.sh; do
			n=$(basename "$(dirname "$k")")
			stage "kext.$n" traced "kext.$n" "$k" || true
		done
	fi

	records "$llvm"
	apple_scripts > "$OUT/apple-scripts.txt" 2>&1 || true
	# the toolchain's own build logs (cctools, MIG), text
	[ ! -d "$TC/logs" ] || cp -r "$TC/logs" "$OUT/logs/toolchain"
	df -h / > "$OUT/logs/df.txt"
	awk '$2 != 0 { bad = 1 } END { exit bad }' "$OUT/stages.txt"
}

# strace's records with each call on one line: an "<unfinished ...>" line joined with its "<... execve resumed>"
joined() {
	awk '{
		pid = $1; line = $0; sub(/^[0-9]+ +/, "", line)
		if (line ~ / <unfinished \.\.\.>$/) { sub(/ <unfinished \.\.\.>$/, "", line); part[pid] = line; next }
		if (line ~ /^<\.\.\. execve resumed>/) { sub(/^<\.\.\. execve resumed>/, "", line); line = part[pid] line; delete part[pid] }
		print pid " " line
	}' "$1"
}

records() {
	local llvm=$1 f n d
	mkdir -p "$OUT/norm"
	for f in "$OUT"/strace/*; do
		[ -f "$f" ] && [ "${f%.xz}" = "$f" ] || continue
		n=${f##*/}
		joined "$f" > "$f.joined"
		# Task 5: the successful execve of LLVM's clang and of ld64, pids and environment blocks out, strace's padding
		# before "=" out, the side's directories as tokens, temporary names as one (clang's and configure's
		# NAME-XXXXXX.EXT, mktemp's mig.XXXXXX and cgXXXXXX, MIG's NAME.PID.c in it), sorted
		grep -E '^[0-9]+ execve\("[^"]*/(clang|clang\+\+|x86_64-apple-darwin-ld)", .* = 0$' "$f.joined" |
			sed -E "s/^[0-9]+ +//; s#, 0x[0-9a-f]+ /\\* [0-9]+ vars \\*/\\)#)#; s/\\) +=/) =/; s#$SRC#SRC#g; s#$BASE#BASE#g;
				s#(/tmp/([^\"]*/)?[^\"/]*-)[0-9A-Za-z]{6}(\\.[A-Za-z]+\")#\\1XXXXXX\\3#g;
				s#/(mig\\.|cg)[0-9A-Za-z]{6}/#/\\1XXXXXX/#g; s#(/mig\\.XXXXXX/[^\"/]*)\\.[0-9]+\\.c\"#\\1.PID.c\"#g" |
			LC_ALL=C sort > "$OUT/norm/$n.txt" || true
		# Task 6: every execve of python, and of target-iig
		grep -E '^[0-9]+ execve\("[^"]*/(python[^"/]*|target-iig)"' "$f.joined" |
			sed -E "s/^[0-9]+ +//; s#, 0x[0-9a-f]+ /\\* [0-9]+ vars \\*/\\)#)#" | sed "s#^#$n: #" >> "$OUT/python-iig.txt" || true
		echo "$n $(grep -c ' execve(' "$f.joined") execve, $(grep -c ' execve(.* = 0$' "$f.joined") successful" >> "$OUT/execve-counts.txt"
		rm -f "$f.joined"
		xz -T0 -6 "$f"
	done
	touch "$OUT/python-iig.txt"

	# Task 3: the trees setup made
	for d in "$DV" "$DV"/toolchains/sdks/ios-sdks "$DV"/toolchains/linux-sources/* "$DV"/out/x12377/refer-*; do
		[ -d "$d/.git" ] || [ -f "$d/.git" ] || continue
		echo "${d#"$DV"}/ $(git -C "$d" rev-parse HEAD) changed:$(git -C "$d" status --porcelain | wc -l)"
	done > "$OUT/rev.txt"
	if [ -d "$DV/toolchains" ]; then
		# directories without their size (ext4's grows with what was ever in them)
		(cd "$DV" && find toolchains/sdks toolchains/linux-sources -name .git -prune -o \
			\( -type d -printf '%p - %m %l\n' \) -o -printf '%p %s %m %l\n' | LC_ALL=C sort) > "$OUT/tree.txt" || true
		(cd "$DV/toolchains/linux/appleclang/apple-tools" 2> /dev/null &&
			find . -name 'libclang_rt.cc_kext*' -exec sha256sum {} + | sort -k2) > "$OUT/kext-runtime.txt" || true
	fi

	# Task 5: the binaries
	{
		binary "$BASE/build/xnu/obj/DEVELOPMENT_X86_64/kernel.development" "$llvm"
		binary "$BASE/build/firehose/firehose_buffer.o" "$llvm"
		for f in "$BASE"/build/kexts/*/*.kext/Contents/MacOS/*; do
			[ -f "$f" ] && binary "$f" "$llvm"
		done
	} > "$OUT/binaries.txt" 2>&1
	find "$OUT/logs" -type f -size +20M -exec xz -T0 {} +
}

# What took the place of Apple's Python scripts (the plan's Task 7), as sha256s and exit statuses: on each side the
# AvailabilityVersions headers as made (build/availability) and as installed (the fakeroot's tree), and the answers of
# the SDK's availability.pl that XNU's make_symbol_aliasing.sh runs; on AFTER, Apple's scripts themselves (python3 -I,
# not traced) against beringia on the same real inputs: AvailabilityVersions' data and templates, and XNU's
# vm_sanitize_enforcement.py on the MIG servers the kernel build made, as they are and with their unsafe types made
# safe (which must fail).
apple_scripts() {
	local fr sdk av xnu mach tmp f t x y
	fr=$(setting BERINGIA_FAKEROOT) sdk=$(setting BERINGIA_SDK) av=$DV/out/x12377/refer-AvailabilityVersions
	xnu=$(setting BERINGIA_XNU_SRC)
	echo "## made"
	for f in "$BASE"/build/availability/*.h "$BASE"/build/availability/*.inc; do
		[ -f "$f" ] && echo "${f##*/} $(sha256sum < "$f" | cut -d' ' -f1)"
	done
	echo "## installed (the fakeroot: directories and files with their mode, links with their target, files' sha256)"
	if [ -d "$fr" ]; then
		(cd "$fr" && find . -type d -printf 'dir %p %m\n' -o -type l -printf 'link %p -> %l\n' -o -printf 'file %p %m\n' |
			LC_ALL=C sort)
		(cd "$fr" && find . -type f -print0 | xargs -0 -r sha256sum | awk '{ print "sha256 " $2 " " $1 }' | LC_ALL=C sort)
	fi
	echo "## the SDK's availability.pl (stdout's sha256, exit status)"
	local a out rc
	for a in --ios --macosx --macos --sets; do
		rc=0
		out=$("$sdk/usr/local/libexec/availability.pl" "$a" 2> /dev/null) || rc=$?
		echo "$a $(printf '%s\n' "$out" | sha256sum | cut -d' ' -f1) $rc"
	done
	[ "$SIDE" = after ] || return 0
	tmp=$(mktemp -d)
	echo "## Apple's scripts against beringia on the same inputs (same / DIFFERENT)"
	# availability: a copy beside its data, as the project runs it; beringia as availability.pl beside the same data
	mkdir "$tmp/ref" "$tmp/ber" "$tmp/ref-out" "$tmp/ber-out"
	cp "$av/availability" "$av/availability.dsl" "$tmp/ref/"
	cp "$av/availability.dsl" "$tmp/ber/"
	ln -s "$B" "$tmp/ber/availability.pl"
	for t in "$av"/templates/*; do
		python3 -I "$tmp/ref/availability" --preprocess "$t" "$tmp/ref-out/${t##*/}"; echo "$?" > "$tmp/ref-out/${t##*/}.rc"
		"$tmp/ber/availability.pl" --preprocess "$t" "$tmp/ber-out/${t##*/}"; echo "$?" > "$tmp/ber-out/${t##*/}.rc"
		if cmp -s "$tmp/ref-out/${t##*/}" "$tmp/ber-out/${t##*/}" && cmp -s "$tmp/ref-out/${t##*/}.rc" "$tmp/ber-out/${t##*/}.rc"; then
			echo "same: template ${t##*/} ($(wc -l < "$tmp/ber-out/${t##*/}") lines)"
		else
			echo "DIFFERENT: template ${t##*/}"
		fi
	done
	for a in --ios --macosx --macos --osx --watchos --tvos --bridgeos --driverkit --visionos --xros --sets --nope; do
		x=$(python3 -I "$tmp/ref/availability" "$a" 2> /dev/null; echo "rc $?")
		y=$("$tmp/ber/availability.pl" "$a" 2> /dev/null; echo "rc $?")
		if [ "$x" = "$y" ]; then echo "same: availability $a (${y##*rc })"; else echo "DIFFERENT: availability $a"; fi
	done
	# vm_sanitize_enforcement.py where the build ran it: osfmk/mach's MIG servers
	# (in the kernel's object directory: obj/CONFIG_ARCH/osfmk/CONFIG/mach)
	mach=$(find "$BASE/build/xnu/obj" -name mach_vm_server.h -path '*/osfmk/*' -printf '%h\n' -quit 2> /dev/null)
	if [ -n "$mach" ]; then
		local servers
		servers=$(cd "$mach" && find . -maxdepth 1 -name '*_server.c' -printf '%f\n' | LC_ALL=C sort | tr '\n' ' ')
		echo "MIG servers in ${mach#"$BASE"/}: $servers"
		cp "$mach"/*_server.[ch] "$tmp/"
		mkdir "$tmp/bad"
		cp "$mach"/*_server.[ch] "$tmp/bad/"
		sed -i 's/_ut\([ \t;]\)/_t\1/g' "$tmp/bad/mach_vm_server.h" "$tmp/bad/vm_map_server.h"
		for d in "$tmp" "$tmp/bad"; do
			# shellcheck disable=SC2086 # the server names, one word each
			x=$(cd "$d" && python3 -I "$xnu/tools/vm_sanitize_enforcement.py" $servers 2>&1 > /dev/null | sed "s#$xnu/tools/vm_sanitize_enforcement.py#PROG#"; echo "rc ${PIPESTATUS[0]}")
			# shellcheck disable=SC2086
			y=$(cd "$d" && "$B" xnu vm-sanitize-check $servers 2>&1 > /dev/null | sed "s#$B xnu vm-sanitize-check#PROG#"; echo "rc ${PIPESTATUS[0]}")
			if [ "$x" = "$y" ]; then
				echo "same: vm_sanitize ${d#"$tmp"} ($(grep -c 'Found safe type' <<< "$y") errors, ${y##*rc })"
			else
				echo "DIFFERENT: vm_sanitize ${d#"$tmp"}"
			fi
		done
	else
		echo "DIFFERENT: no MIG servers under build/xnu/obj"
	fi
	rm -rf "$tmp"
}

# --- the two sides ---

# a block: at most N lines of at most 1000 characters each
clip() { cut -c1-1000 | head -n "$1"; }

compare() {
	local b=$1 a=$2 out=$3 f n
	# a report: a diff's status is what it says, not a failure
	set +e +o pipefail
	mkdir -p "$out/diff"
	{
		echo "# Toolchain comparison"
		echo
		for f in "$b" "$a"; do sed 's/^/    /' "$f/meta.txt" 2> /dev/null || echo "    (no records from $f)"; done
		echo
		echo "## Stages (stage, exit status, seconds)"
		paste <(sed 's/^/before: /' "$b/stages.txt" 2> /dev/null) <(sed 's/^/after: /' "$a/stages.txt" 2> /dev/null) | column -t -s $'\t' | sed 's/^/    /'
		echo
		echo "## Tools"
		for f in "$b" "$a"; do sed "s#^#    ${f##*/}: #" "$f/tools.txt" 2> /dev/null || true; done
		echo
		echo "## Task 3: the trees setup made"
		for f in rev.txt tree.txt kext-runtime.txt; do
			if [ ! -s "$b/$f" ] || [ ! -s "$a/$f" ]; then
				echo "- $f: missing on a side"
			elif diff "$b/$f" "$a/$f" > "$out/diff/$f"; then
				echo "- $f: same ($(wc -l < "$a/$f") lines)"
			else
				echo "- $f: DIFFERENT ($(grep -c '^[<>]' "$out/diff/$f") lines differ)"
				clip 40 < "$out/diff/$f" | sed 's/^/    /'
			fi
		done
		echo
		sed 's/^/    /' "$a/rev.txt" 2> /dev/null || true
		echo
		echo "## Task 5: the compile and link commands (successful execve of clang, clang++, x86_64-apple-darwin-ld)"
		for f in "$b"/norm/*.txt "$a"/norm/*.txt; do [ -f "$f" ] && echo "${f##*/}"; done | sort -u | while read -r n; do
			if [ ! -f "$b/norm/$n" ] || [ ! -f "$a/norm/$n" ]; then
				echo "- ${n%.txt}: on one side only"
			elif diff "$b/norm/$n" "$a/norm/$n" > "$out/diff/$n"; then
				echo "- ${n%.txt}: same ($(wc -l < "$a/norm/$n") commands)"
			else
				echo "- ${n%.txt}: DIFFERENT (before $(wc -l < "$b/norm/$n"), after $(wc -l < "$a/norm/$n") commands; $(grep -c '^<' "$out/diff/$n") only before, $(grep -c '^>' "$out/diff/$n") only after)"
				clip 20 < "$out/diff/$n" | sed 's/^/    /'
			fi
		done
		echo
		echo "## Task 5: the binaries"
		compare_binaries "$b/binaries.txt" "$a/binaries.txt"
		echo
		echo "## Task 6: Python (and target-iig)"
		echo "AFTER, every successful execve of python* or target-iig (setup, the KDK import, xnu prepare, fakeroot, build, the kexts):"
		if grep -q ' = 0$' "$a/python-iig.txt" 2> /dev/null; then grep ' = 0$' "$a/python-iig.txt" | clip 100 | sed 's/^/    /'; else echo "    none"; fi
		echo "AFTER, failed ones (a PATH search's misses): $(grep -vc ' = 0$' "$a/python-iig.txt" 2> /dev/null)"
		echo "BEFORE (expected: darwin-tool.py, DroidVM's scripts, the kexts' plistlib), successful ones per record:"
		grep ' = 0$' "$b/python-iig.txt" 2> /dev/null | cut -d: -f1 | sort | uniq -c | sed 's/^/    /'
		grep -h 'target-iig' "$b/python-iig.txt" "$a/python-iig.txt" 2> /dev/null | clip 5 | sed 's/^/    target-iig: /' || true
		echo
		echo "## Task 7: what took the place of Apple's Python scripts"
		if [ ! -s "$b/apple-scripts.txt" ] || [ ! -s "$a/apple-scripts.txt" ]; then
			echo "- apple-scripts.txt: missing on a side"
		else
			# the made headers, the installed tree and the SDK script's answers: the side before the comparisons
			sed '/^## Apple/,$d' "$b/apple-scripts.txt" > "$out/diff/apple-before.txt"
			sed '/^## Apple/,$d' "$a/apple-scripts.txt" > "$out/diff/apple-after.txt"
			if diff "$out/diff/apple-before.txt" "$out/diff/apple-after.txt" > "$out/diff/apple-scripts.txt"; then
				echo "- headers made and installed, availability.pl's answers: same ($(grep -c . "$out/diff/apple-after.txt") lines)"
			else
				echo "- headers made and installed, availability.pl's answers: $(grep -c '^[<>]' "$out/diff/apple-scripts.txt") lines differ"
				clip 40 < "$out/diff/apple-scripts.txt" | sed 's/^/    /'
			fi
			sed -n '/^## made/,/^## installed/p' "$a/apple-scripts.txt" | sed '$d' | sed 's/^/    /'
			sed -n '/^## Apple/,$p' "$a/apple-scripts.txt" | clip 60 | sed 's/^/    /'
		fi
		echo
		echo "## execve counts"
		paste <(sed 's/^/before: /' "$b/execve-counts.txt" 2> /dev/null) <(sed 's/^/after: /' "$a/execve-counts.txt" 2> /dev/null) | column -t -s $'\t' | sed 's/^/    /'
	} > "$out/comparison.txt"
	cat "$out/comparison.txt"
}

# per binary: identical (sha256), else whether llvm-size -m agrees and which sections differ
compare_binaries() {
	local b=$1 a=$2 name
	[ -s "$b" ] && [ -s "$a" ] || { echo "- missing on a side"; return; }
	grep '^== ' "$a" "$b" | sed 's/^[^:]*:== //' | sort -u | while read -r name; do
		local x y
		x=$(awk -v n="== $name" '$0 == n { on = 1; next } /^== / { on = 0 } on' "$b")
		y=$(awk -v n="== $name" '$0 == n { on = 1; next } /^== / { on = 0 } on' "$a")
		if [ -z "$x" ] || [ -z "$y" ] || [ "$x" = missing ] || [ "$y" = missing ]; then
			echo "- $name: missing on a side"
		elif [ "$(grep '^sha256' <<< "$x")" = "$(grep '^sha256' <<< "$y")" ]; then
			echo "- $name: identical"
		else
			if diff <(grep '^size' <<< "$x") <(grep '^size' <<< "$y") > /dev/null; then
				echo "- $name: differs; llvm-size -m the same"
			else
				echo "- $name: differs; llvm-size -m DIFFERENT"
				diff <(grep '^size' <<< "$x") <(grep '^size' <<< "$y") | clip 20 | sed 's/^/    /'
			fi
			diff <(grep -E '^(section|version|uuid|loadcommands|symtab|oso)' <<< "$x") <(grep -E '^(section|version|uuid|loadcommands|symtab|oso)' <<< "$y") | grep '^[<>]' | clip 30 | sed 's/^/    /'
		fi
	done
}

case ${1:-} in
free-disk) free_disk ;;
pins) pins ;;
fetch) fetch "$2" "$3" ;;
side) side "$2" "$3" "$4" "$5" "$6" ;;
compare) compare "$2" "$3" "$4" ;;
*) sed -n '9,16p' "$0" >&2; exit 2 ;;
esac
