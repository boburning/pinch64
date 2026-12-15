# SPDX-License-Identifier: GPL-3.0-or-later
# Build with the pinned libdragon and toolchain named in README.md.
BUILD_DIR = build
include $(N64_INST)/include/n64.mk

all: rdpscene.z64
$(BUILD_DIR)/rdpscene.elf: $(BUILD_DIR)/src/rdpscene.o
rdpscene.z64: N64_ROM_TITLE = "RDP scene"
clean:
	rm -rf $(BUILD_DIR) rdpscene.z64
.PHONY: all clean
