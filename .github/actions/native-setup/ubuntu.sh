#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Runner bootstrap before Rust is installed. Keep Ubuntu's signed sources
# and mirror fallback independent from other preinstalled package feeds.
set -euo pipefail
packages=(libvulkan1 mesa-vulkan-drivers)
case "$1" in
  mirror)
    if [[ -f /etc/apt/apt-mirrors.txt ]]; then
      sudo sed -Ei 's@^(https://archive\.ubuntu\.com/ubuntu/[[:blank:]]+)priority:[0-9]+([[:blank:]]|$)@\1priority:0\2@' /etc/apt/apt-mirrors.txt
    fi
    exit 0 ;;
  core)
    packages+=(gdb) ;;
  native|player)
    # SDL builds from source and loads these libraries at run time.
    packages+=(
      cmake pkg-config
      libasound2-dev libpulse-dev libpipewire-0.3-dev libjack-dev libsndio-dev
      libx11-dev libxext-dev libxrandr-dev libxcursor-dev libxfixes-dev
      libxi-dev libxss-dev libxtst-dev libxkbcommon-dev
      libwayland-dev wayland-protocols libdecor-0-dev
      libdrm-dev libgbm-dev libgl-dev libegl-dev
      libdbus-1-dev libibus-1.0-dev libudev-dev
    )
    if [[ $1 == player ]]; then
      packages+=(
        libfontconfig-dev fonts-dejavu-core xvfb xauth libxkbcommon-x11-0
        squashfs-tools fuse3 desktop-file-utils libglib2.0-bin
      )
    fi ;;
  *) echo "Unknown Ubuntu setup $1" >&2; exit 2 ;;
esac

ubuntu=/etc/apt/sources.list.d/ubuntu.sources
test -s "$ubuntu"
apt=(sudo apt-get -o "Dir::Etc::SourceList=$ubuntu" -o Dir::Etc::SourceParts=-)
"${apt[@]}" update -q --error-on=any
"${apt[@]}" install --yes -q --no-install-recommends "${packages[@]}"
dpkg-query -W libvulkan1 mesa-vulkan-drivers
