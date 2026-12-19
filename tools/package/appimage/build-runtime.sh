#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Build the AppImage type 2 runtime inside the pinned Alpine root that
# appimage.py imports. /in holds the checked source archives (read-only) and
# /out receives runtime-x86_64 and packages.txt. Every build uses the same
# paths, so two builds give the same bytes. Mirrors the upstream recipe at the
# pinned commit (scripts/common/install-dependencies.sh and
# scripts/build-runtime.sh), with zstd built from source and without
# mimalloc, which runtime.c does not use.
set -eu
apk add --no-cache --quiet clang lld make meson ninja-build pkgconf patch linux-headers binutils
apk info -v | sort > /out/packages.txt
grep -qx "musl-1.2.5-r[0-9]*" /out/packages.txt || { echo "expected musl 1.2.5" >&2; exit 1; }

mkdir /build
cd /build
export CC=clang
export CFLAGS="-Os -ffunction-sections -fdata-sections -ffile-prefix-map=/build=."
mkdir type2-runtime
tar xzf /in/type2-runtime-*.tar.gz -C type2-runtime --strip-components 1

tar xJf /in/fuse-3.15.0.tar.xz
cd fuse-3.15.0
patch -p1 < ../type2-runtime/patches/libfuse/mount.c.diff
meson setup build --prefix=/usr --default-library=static \
    -Dutils=false -Dexamples=false -Dtests=false -Duseroot=false -Dinitscriptdir= -Dudevrulesdir=/tmp
ninja -C build install
cd ..

tar xzf /in/zstd-1.5.7.tar.gz
make -C zstd-1.5.7/lib -j"$(nproc)" install-static install-includes PREFIX=/usr/local

tar xzf /in/squashfuse-0.5.2.tar.gz
cd squashfuse-0.5.2
./configure --disable-demo --disable-high-level --without-zlib --without-xz --without-lzo \
    --without-lz4 --with-zstd=/usr/local LDFLAGS=-static
make -j"$(nproc)"
make install
install -m 644 ./*.h /usr/local/include/squashfuse
cd ..

cd type2-runtime/src/runtime
printf '%s' "https://github.com/AppImage/type2-runtime/commit/$(cat /in/type2-runtime.commit | cut -c1-7)" > version
make runtime LIBS="-lsquashfuse -lsquashfuse_ll -lzstd -lfuse3"
strip --strip-debug --strip-unneeded runtime
# The classic magic bytes, after strip, as upstream writes them.
printf 'AI\002' | dd of=runtime bs=1 count=3 seek=8 conv=notrunc 2>/dev/null
cp runtime /out/runtime-x86_64
