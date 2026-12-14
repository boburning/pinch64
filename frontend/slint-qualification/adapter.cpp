// SPDX-License-Identifier: GPL-3.0-or-later
// Temporary research adapter. Compile against the existing authoritative ABI,
// rather than duplicating PinchView's complete layout in another language.
#include "../qt/bridge.h"

extern "C" {
struct QualificationView {
    std::uint32_t phase, pending, problem, conflicts;
    std::uint64_t fields, guestTicks, audioBatches, shortPulls;
    std::uint64_t workNs, pacingRequests;
    std::uint32_t width, height, deviceType, vendorId, driverVersion;
    std::uint32_t gamepadRevision, missingGamepads, saveDevice;
    bool frameChanged, saveBlocked, audioUnavailable;
    const std::uint8_t *rgba;
};
using Receive = void (*)(void *, const QualificationView *);
struct ReceiveContext { void *context; Receive receive; };

void qualification_poll(PinchPlayer *player, bool service, void *context, Receive receive)
{
    ReceiveContext receiver{context, receive};
    pinch_player_poll(player, service, &receiver, [](void *opaque, const PinchView *view) {
        const auto receiver = static_cast<ReceiveContext *>(opaque);
        const QualificationView result{
            view->phase, view->pending, view->problem, view->conflicts,
            view->fields, view->guestTicks, view->audioHealth.batches,
            view->audioHealth.pulls.shortPulls, view->pacingHealth.workNs,
            view->pacingHealth.requests, view->width, view->height,
            view->vulkan.deviceType, view->vulkan.vendorId, view->vulkan.driverVersion,
            view->gamepadRevision, view->missingGamepads,
            static_cast<std::uint32_t>(view->saveDevice),
            view->frameChanged, view->saveBlocked, view->audioUnavailable, view->rgba
        };
        receiver->receive(receiver->context, &result);
    });
}
}
