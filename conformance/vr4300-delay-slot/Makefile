# SPDX-License-Identifier: GPL-3.0-or-later

.DEFAULT_GOAL := all
BUILD_DIR := build
N64_ROM_ELFCOMPRESS := 1

ifndef N64_INST
$(error Set N64_INST to the installed libdragon SDK directory)
endif
include $(N64_INST)/include/n64.mk

.PHONY: all
all: slot-beq.z64 slot-bgezal.z64

$(BUILD_DIR)/slot-beq.elf: $(BUILD_DIR)/src/beq.o $(BUILD_DIR)/src/probe.o $(BUILD_DIR)/src/paths.o
$(BUILD_DIR)/slot-bgezal.elf: $(BUILD_DIR)/src/bgezal.o $(BUILD_DIR)/src/probe.o $(BUILD_DIR)/src/paths.o

slot-beq.z64: N64_ROM_TITLE = "VR4300 Slot BEQ"
slot-bgezal.z64: N64_ROM_TITLE = "VR4300 Slot BGEZAL"

-include $(wildcard $(BUILD_DIR)/src/*.d)
