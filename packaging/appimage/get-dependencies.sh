#!/bin/sh
# Prepares the Arch Linux container the AppImage is made in (`cargo xtask package-linux --appimage` runs this in
# ghcr.io/pkgforge-dev/archlinux, then make-appimage.sh): Anylinux's packaging tools, the libraries gravecord loads,
# and Anylinux's debloated Mesa, whose drivers need no LLVM and work on older kernels. After Anylinux's template
# get-dependencies.sh and its setup action (https://github.com/pkgforge-dev/Anylinux-AppImages, MIT).

set -eu

# The tools, pinned: newer ones are taken by bumping the commit and both checksums.
ANYLINUX_COMMIT=b00d53f92c825818f3d86c77bad577d79acc17d2
QUICK_SHARUN_SHA=7b5cc70a34dce1bf5f3be20918f6d97f9732fc7d38201f4e8044452b5180b742
DEBLOATED_PKGS_SHA=ed6040110f3c5793be0cb577dc60f2922c90a32ba7e108e37cc1aa0e49fed43b
TOOLS_DIR=/usr/local/bin

echo "Installing packaging dependencies..."
echo "---------------------------------------------------------------"
# A slow or failing mirror fails a whole transaction: try again, up to three times, with the next mirror.
_pacman() {
	for _ in 1 2 3; do
		if pacman "$@"; then
			return 0
		fi
		>&2 echo "pacman failed; trying again"
		sleep 5
	done
	return 1
}

pacman-key --init
_pacman -Syy --noconfirm archlinux-keyring
_pacman -Syu --noconfirm \
	base-devel \
	patchelf \
	strace \
	wget \
	xorg-server-xvfb \
	zsync

_get_tool() {
	url=https://raw.githubusercontent.com/pkgforge-dev/Anylinux-AppImages/$ANYLINUX_COMMIT/useful-tools/$2
	wget --retry-connrefused --tries=30 -qO "$TOOLS_DIR/$1" "$url"
	if ! echo "$3  $TOOLS_DIR/$1" | sha256sum -c - >/dev/null 2>&1; then
		>&2 echo "$2 does not match its pinned checksum"
		exit 1
	fi
	chmod +x "$TOOLS_DIR/$1"
}
mkdir -p "$TOOLS_DIR"
_get_tool quick-sharun quick-sharun.sh "$QUICK_SHARUN_SHA"
_get_tool get-debloated-pkgs get-debloated-pkgs.sh "$DEBLOATED_PKGS_SHA"

echo "Installing package dependencies..."
echo "---------------------------------------------------------------"
# What the binary links and loads: the PKGBUILD's runtime dependencies, with GStreamer's plugins for screen capture,
# the hardware encoders and decoders, the parsers and HEVC. pipewire-jack stands in for the JACK library the plugins
# pull in, as the jack2 one only works against a server of its own version.
_pacman -S --noconfirm --needed \
	alsa-lib \
	dbus \
	fontconfig \
	freetype2 \
	glib2 \
	gst-libav \
	gst-plugin-pipewire \
	gst-plugin-va \
	gst-plugins-bad \
	gst-plugins-base \
	gst-plugins-good \
	gstreamer \
	libpulse \
	libxcb \
	libxkbcommon \
	libxkbcommon-x11 \
	pipewire \
	pipewire-jack \
	speech-dispatcher \
	vulkan-icd-loader \
	wayland

echo "Installing debloated packages..."
echo "---------------------------------------------------------------"
# A stalled download fails and is retried instead of waiting forever (wget has no read timeout of its own here).
printf 'timeout = 60\ntries = 5\n' > /etc/wgetrc.gravecord
export WGETRC=/etc/wgetrc.gravecord
# Last: a pacman -S after this would bring back the bloated packages.
get-debloated-pkgs --add-common --prefer-nano
