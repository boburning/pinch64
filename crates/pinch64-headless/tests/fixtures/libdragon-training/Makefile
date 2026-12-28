# SPDX-License-Identifier: GPL-3.0-or-later
# Build with the pinned libdragon and toolchain named in README.md.
BUILD_DIR = build
include $(N64_INST)/include/n64.mk

all: training.z64
$(BUILD_DIR)/training.elf: $(BUILD_DIR)/src/training.o
training.z64: N64_ROM_TITLE = "PGO training"
clean:
	rm -rf $(BUILD_DIR) training.z64
.PHONY: all clean
