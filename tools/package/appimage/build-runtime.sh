#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Build the AppImage type 2 runtime inside the pinned Alpine root that
# appimage.py imports. /in holds the source archives appimage.py checked
# (read-only); /out receives runtime-x86_64, packages.txt (the Alpine
# packages installed) and link-inputs.txt (every object and archive the
# final link read). MUSL_DEV is the exact musl-dev package appimage.py pins.
# Every build uses the same paths, so two builds give the same bytes.
# Follows the upstream recipe at the pinned commit
# (scripts/common/install-dependencies.sh, scripts/build-runtime.sh), except
# that zstd is built from source rather than Alpine's zstd-static, and
# mimalloc, which upstream links only to replace musl's malloc, is left out.
set -eu
apk add --no-cache --quiet clang lld make meson pkgconf patch linux-headers binutils
apk info -v | sort > /out/packages.txt
grep -qx "$MUSL_DEV" /out/packages.txt || { echo "expected $MUSL_DEV" >&2; exit 1; }
commit=$(cat /in/type2-runtime.commit)

mkdir /build
cd /build
export CC=clang
mkdir type2-runtime
tar xzf "/in/type2-runtime-$(echo "$commit" | cut -c1-12).tar.gz" -C type2-runtime --strip-components 1

# zstd with its own -O3 (its Makefile sets CFLAGS only when unset); MOREFLAGS
# adds the path map.
tar xzf /in/zstd-1.5.7.tar.gz
make -C zstd-1.5.7/lib -j"$(nproc)" MOREFLAGS="-ffile-prefix-map=/build=." \
    install-static install-includes PREFIX=/usr/local

export CFLAGS="-Os -ffunction-sections -fdata-sections -ffile-prefix-map=/build=."
tar xJf /in/fuse-3.15.0.tar.xz
cd fuse-3.15.0
patch -p1 < ../type2-runtime/patches/libfuse/mount.c.diff
meson setup build --prefix=/usr --default-library=static \
    -Dutils=false -Dexamples=false -Dtests=false -Duseroot=false -Dinitscriptdir= -Dudevrulesdir=/tmp
ninja -C build install
cd ..

tar xzf /in/squashfuse-0.5.2.tar.gz
cd squashfuse-0.5.2
./configure --disable-demo --disable-high-level --without-zlib --without-xz --without-lzo \
    --without-lz4 --with-zstd=/usr/local LDFLAGS=-static
make -j"$(nproc)"
make install
install -m 644 ./*.h /usr/local/include/squashfuse
cd ..

cd type2-runtime/src/runtime
printf '%s' "https://github.com/AppImage/type2-runtime/commit/$(echo "$commit" | cut -c1-7)" > version
make runtime LIBS="-lsquashfuse -lsquashfuse_ll -lzstd -lfuse3 -Wl,--trace" > link.txt
cat link.txt
# clang compiles runtime.c to a temporary object with a random name.
grep -v '^clang ' link.txt | sed -E -e 's@^/build/@./@' -e 's@^/tmp/runtime-[[:alnum:]]+\.o$@runtime.o (runtime.c)@' \
    | sort -u > /out/link-inputs.txt
strip --strip-debug --strip-unneeded runtime
# The classic magic bytes, after strip, as upstream writes them.
printf 'AI\002' | dd of=runtime bs=1 count=3 seek=8 conv=notrunc 2>/dev/null
cp runtime /out/runtime-x86_64
