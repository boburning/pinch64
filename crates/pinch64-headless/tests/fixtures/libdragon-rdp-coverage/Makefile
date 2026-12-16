# SPDX-License-Identifier: GPL-3.0-or-later
# Build with the pinned libdragon and toolchain named in README.md.
BUILD_DIR = build
include $(N64_INST)/include/n64.mk

all: rdpcoverage.z64
$(BUILD_DIR)/rdpcoverage.elf: $(BUILD_DIR)/src/rdpcoverage.o
rdpcoverage.z64: N64_ROM_TITLE = "RDP coverage"
clean:
	rm -rf $(BUILD_DIR) rdpcoverage.z64
.PHONY: all clean
