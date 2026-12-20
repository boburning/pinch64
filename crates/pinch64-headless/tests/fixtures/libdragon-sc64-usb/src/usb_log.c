// SPDX-License-Identifier: GPL-3.0-or-later
// Sends debug text through the SummerCart64 USB port with libdragon's
// UNFLoader driver, then waits forever.
#include <libdragon.h>

int main(void)
{
    if (!debug_init_usblog()) {
        // No flashcart USB port was found: nothing can be reported.
        while (1) {}
    }
    debugf("P64-USB start\n");
    for (int line = 0; line < 3; line++) {
        debugf("P64-USB line %d\n", line);
    }
    debugf("P64-USB done\n");
    while (1) {}
}
