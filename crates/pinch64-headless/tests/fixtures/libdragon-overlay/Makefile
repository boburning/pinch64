# SPDX-License-Identifier: GPL-3.0-or-later
# Build with the pinned libdragon and toolchain named in README.md.
BUILD_DIR = build
include $(N64_INST)/include/n64.mk

all: overlay.z64 overlay.elf
$(BUILD_DIR)/overlay.elf: $(BUILD_DIR)/src/overlay.o
overlay.z64: N64_ROM_TITLE = "Overlay"
# The symbol table without DWARF, for `--symbols`.
overlay.elf: $(BUILD_DIR)/overlay.elf
	$(N64_OBJCOPY) --strip-debug $< $@
clean:
	rm -rf $(BUILD_DIR) overlay.z64 overlay.elf
.PHONY: all clean
