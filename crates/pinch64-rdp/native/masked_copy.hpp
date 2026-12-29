// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include <cstddef>
#include <cstdint>
#include <cstring>

namespace Pinch64
{
// One mask byte per RDRAM byte. A partial group can contain CPU writes,
// so even storing the old value back to an unmarked byte is incorrect.
inline void masked_copy(uint8_t *dst, const uint8_t *data, const uint8_t *mask, size_t size)
{
	constexpr size_t group = 64;
	while (size >= group)
	{
		// Read the mask once before the data. Neither mapping needs
		// stronger alignment than a byte.
		uint64_t words[group / sizeof(uint64_t)];
		std::memcpy(words, mask, group);
		uint64_t any = 0, all = UINT64_MAX;
		for (auto word : words)
		{
			any |= word;
			all &= word;
		}

		if (all == UINT64_MAX)
			std::memcpy(dst, data, group);
		else if (any)
		{
			uint8_t bytes[group];
			std::memcpy(bytes, words, group);
			for (size_t i = 0; i < group; i++)
				if (bytes[i])
					dst[i] = data[i];
		}
		mask += group;
		data += group;
		dst += group;
		size -= group;
	}

	for (size_t i = 0; i < size; i++)
		if (mask[i])
			dst[i] = data[i];
}
}
