# SPDX-License-Identifier: GPL-3.0-or-later
# Build with the pinned libdragon and toolchain named in README.md.
BUILD_DIR = build
include $(N64_INST)/include/n64.mk

all: crash.z64 crash.elf
$(BUILD_DIR)/crash.elf: $(BUILD_DIR)/src/crash.o
crash.z64: N64_ROM_TITLE = "Crash"
# The symbol table without DWARF, for `cartridge boot --symbols`.
crash.elf: $(BUILD_DIR)/crash.elf
	$(N64_OBJCOPY) --strip-debug $< $@
clean:
	rm -rf $(BUILD_DIR) crash.z64 crash.elf
.PHONY: all clean
