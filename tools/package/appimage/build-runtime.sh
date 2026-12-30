#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# This adapter runs inside a minimal Alpine root with apk and no Rust
# toolchain. The host supplies pinned names and /in read-only. Use the
# upstream build recipe with source zstd and musl's own allocator.
set -eu
apk add --no-cache --quiet clang lld make meson pkgconf patch linux-headers binutils
apk info -v | sort > /out/packages.txt
grep -qx "$MUSL_DEV" /out/packages.txt || { echo "expected $MUSL_DEV" >&2; exit 1; }

mkdir /build
cd /build
export CC=clang
mkdir type2-runtime
tar xzf "/in/$RUNTIME_ARCHIVE" -C type2-runtime --strip-components 1

# Keep the upstream folder names for reproducible source references.
tar xzf "/in/$ZSTD_ARCHIVE"
make -C "${ZSTD_ARCHIVE%.tar.gz}/lib" -j"$BUILD_JOBS" MOREFLAGS="-ffile-prefix-map=/build=." \
    install-static install-includes PREFIX=/usr/local

export CFLAGS="-Os -ffunction-sections -fdata-sections -ffile-prefix-map=/build=."
tar xJf "/in/$LIBFUSE_ARCHIVE"
cd "${LIBFUSE_ARCHIVE%.tar.xz}"
patch -p1 < ../type2-runtime/patches/libfuse/mount.c.diff
meson setup build --prefix=/usr --default-library=static \
    -Dutils=false -Dexamples=false -Dtests=false -Duseroot=false -Dinitscriptdir= -Dudevrulesdir=/tmp
ninja -j"$BUILD_JOBS" -C build install
cd ..

tar xzf "/in/$SQUASHFUSE_ARCHIVE"
cd "${SQUASHFUSE_ARCHIVE%.tar.gz}"
./configure --disable-demo --disable-high-level --without-zlib --without-xz --without-lzo \
    --without-lz4 --with-zstd=/usr/local LDFLAGS=-static
make -j"$BUILD_JOBS"
make install
install -m 644 ./*.h /usr/local/include/squashfuse
cd ..

cd type2-runtime/src/runtime
printf '%s' "$RUNTIME_VERSION" > version
make runtime LIBS="-lsquashfuse -lsquashfuse_ll -lzstd -lfuse3 -Wl,--trace" > /out/link.txt
cat /out/link.txt
strip --strip-debug --strip-unneeded runtime
cp runtime /out/runtime-x86_64
