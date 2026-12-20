# SPDX-License-Identifier: GPL-3.0-or-later
# Build with the pinned libdragon and toolchain named in README.md.
BUILD_DIR = build
include $(N64_INST)/include/n64.mk

all: usblog.z64
$(BUILD_DIR)/usblog.elf: $(BUILD_DIR)/src/usb_log.o
usblog.z64: N64_ROM_TITLE = "USB log"
clean:
	rm -rf $(BUILD_DIR) usblog.z64
.PHONY: all clean
