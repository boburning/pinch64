// SPDX-License-Identifier: GPL-3.0-or-later
// Standalone check for the Android ARM64 mirror readback on Linux or Android.
#include "masked_copy.hpp"

#include <array>
#include <cassert>
#include <cstdio>
#include <sys/mman.h>
#include <unistd.h>

#ifdef NDEBUG
#error These checks need assertions enabled.
#endif

namespace
{
// Exercise unknown inputs, as in a mapped GPU buffer.
auto *volatile copy = Pinch64::masked_copy;

void check_values(unsigned shift)
{
	std::array<uint8_t, 2112> data, dst, mask;
	// Encode the source index in two seven-bit passes. Together they
	// distinguish every position, even across unaligned group boundaries.
	// The high bit keeps every selected byte distinct from the sentinel.
	for (size_t i = 0; i < data.size(); i++)
		data[i] = uint8_t(0x80 | ((i >> shift) & 0x7f));

	for (size_t len : {0, 1, 31, 63, 64, 65, 127, 128, 129, 1024, 2048})
		for (size_t offset = 0; offset < 64; offset++)
			for (unsigned pattern = 0; pattern < 6; pattern++)
			{
				dst.fill(0x5a);
				auto expected = dst;
				for (size_t i = 0; i < len; i++)
				{
					const bool lane = (i % 64) == offset;
					const uint8_t masks[] = {0, 0xff, uint8_t(lane), uint8_t(!lane ? 0xff : 0),
					                         uint8_t((i * 37) & 0x81), uint8_t((i & 64) ? 0xff : 0)};
					mask[63 - offset + i] = masks[pattern];
					if (masks[pattern])
						expected[offset + i] = data[i + 1];
				}
				copy(dst.data() + offset, data.data() + 1, mask.data() + 63 - offset, len);
				assert(dst == expected);
			}
}

// A blend that writes back the original values would pass check_values.
// Put the unselected bytes on the read-only side of a page boundary.
void check_access()
{
	const size_t page = size_t(sysconf(_SC_PAGESIZE));
	assert(page >= 1024);
	auto *mem = static_cast<uint8_t *>(mmap(nullptr, page * 4, PROT_READ | PROT_WRITE,
	                                        MAP_PRIVATE | MAP_ANONYMOUS, -1, 0));
	assert(mem != MAP_FAILED);
	auto *dst = mem + page;
	auto *mask = mem + 3 * page - 1024;
	std::array<uint8_t, 1024> data{};
	data.fill(0xc3);
	assert(mprotect(dst, page, PROT_READ) == 0);
	assert(mprotect(mem + 3 * page, page, PROT_NONE) == 0);
	for (size_t count = 0; count < 128; count++)
	{
		std::memset(mask, 0, 1024);
		std::memset(mask, 0xff, count);
		copy(dst - count, data.data(), mask, 1024);
	}
	// The mapped mask ends exactly at the guard. An empty mask must not
	// read data or write the destination, even for a complete page.
	std::memset(mask, 0, 1024);
	copy(dst, mem + 3 * page, mask, 1024);
	assert(munmap(mem, page * 4) == 0);
}
}

int main()
{
	check_values(0);
	check_values(7);
	check_access();
	std::puts("Masked copy checks passed");
}
