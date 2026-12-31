#!/bin/sh
# x86Sim on Linux, in one command: installs the latest release for this user, or updates the one that is there.
#   curl -fsSL https://raw.githubusercontent.com/x86sim/x86sim/main/build/release/install.sh | sh
# No root, nothing outside the home folder:
#   $XDG_DATA_HOME/x86sim (default ~/.local/share/x86sim): the AppImage, checked against the release's SHA256SUMS
#   ~/.local/bin/x86sim: the command, a link to x86sim.AppImage there (AppRun and update.rs keep that one right)
#   the app menu entry (desktop.rs)
# The computer's check, the host programs and iOS are the Setup page's job, at the first start.
set -eu

RELEASES=https://github.com/x86sim/x86sim/releases
GUIDE=https://github.com/x86sim/x86sim/blob/main/docs/GETTING-STARTED.md

die() {
	echo "x86Sim install: $*" >&2
	exit 1
}

# the AppImage $name is here and is the release's (Ubuntu 26.04's sha256sum prints with --status too)
matches() {
	[ -f "$name" ] && echo "$sum" | sha256sum -c > /dev/null 2>&1
}

# everything is in a function called on the last line: a download cut short by the network runs nothing
main() {
	[ "$(uname -s) $(uname -m)" = "Linux x86_64" ] || die "x86Sim needs Linux on an x86-64 computer, this is $(uname -s) $(uname -m)"
	[ -z "${SUDO_USER:-}" ] || die "run it as yourself, without sudo: it installs into your home folder"
	[ ! -e /etc/NIXOS ] || die "NixOS needs appimage-run, see $GUIDE#nixos"
	need="x86Sim needs glibc 2.39 or newer (Ubuntu 24.04, Debian 13, Fedora 40, Arch)"
	glibc=$(getconf GNU_LIBC_VERSION 2> /dev/null) || die "$need, this system has another C library"
	[ "$(printf '%s\n' 2.39 "${glibc#glibc }" | sort -V | head -n 1)" = 2.39 ] || die "$need, this system has ${glibc#glibc }"
	command -v curl > /dev/null || die "curl is missing, install it with your package manager"

	data=${X86SIM_DATA:-${XDG_DATA_HOME:-$HOME/.local/share}/x86sim}
	app=$data/x86sim.AppImage
	if [ -x "$app" ]; then
		"$app" update < /dev/null
	else
		sums=$(curl -fsSL "$RELEASES/latest/download/SHA256SUMS") || die "couldn't reach $RELEASES"
		sum=$(echo "$sums" | grep -- '-x86_64\.AppImage$') || die "the latest release lists no AppImage"
		name=${sum##* }
		version=${name#x86sim-}
		version=${version%-x86_64.AppImage}
		mkdir -p "$data"
		cd "$data"
		# the file keeps the release's name: x86sim.AppImage is a link that AppRun makes
		if ! matches; then
			echo "Downloading x86Sim $version"
			curl -fL --progress-bar --retry 3 -o "$name.part" "$RELEASES/download/v$version/$name" || die "the download failed, run this again"
			mv "$name.part" "$name"
			matches || { rm -f "$name"; die "the download doesn't match the release's checksum, run this again"; }
		fi
		chmod +x "$name"
		"./$name" version < /dev/null || die "the AppImage doesn't start. If FUSE is missing, install the package fuse3 and run this again, or see $GUIDE#when-something-doesnt-work"
	fi

	bin=$HOME/.local/bin/x86sim
	if [ ! -e "$bin" ]; then
		mkdir -p "$HOME/.local/bin"
		ln -sfn "$app" "$bin"
	elif [ "$(readlink -f "$bin")" != "$(readlink -f "$app")" ]; then
		echo "$bin is something else and stays as it is. x86Sim is $app"
		bin=$app
	fi
	"$app" install-desktop < /dev/null || true

	echo
	echo "x86Sim is installed. Start it from the app menu, or with:"
	if [ "$(command -v x86sim)" = "$bin" ]; then echo "  x86sim"; else
		echo "  $bin"
		[ "$bin" = "$app" ] || echo "To write just x86sim, add ~/.local/bin to your PATH (some systems do at the next login)."
	fi
	echo "Setup then downloads iOS from Apple (about 8 GB) and makes your first iPhone."
}

main "$@"
