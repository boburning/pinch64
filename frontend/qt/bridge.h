// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include <cstddef>
#include <cstdint>

// Synchronous, GUI-thread-only ABI for crates/pinch64-qt. The handle belongs to
// create/destroy. PinchText, view pixels and menu commands are borrowed for the duration of
// their call or callback. Callbacks must not reenter Rust.
// Frame-ready callbacks run on the session worker. They must return promptly
// and may only schedule GUI work. The context stays valid through destroy,
// which joins the worker.
extern "C" {
struct PinchPlayer;
enum class PinchSaveDevice : std::uint32_t { Absent, Eeprom, Sram, FlashRam };
struct PinchText {
    const std::uint8_t *data;
    std::size_t size;
};
struct PinchKeys { std::uint8_t codes[18]; };
enum class PinchKeyChange : std::uint32_t { Saved, Invalid, Failed, Unsynced };
enum class PinchKeyEdit : std::uint32_t { Bind, Default, LeftHand, RightHand };
enum class PinchCardImport : std::uint32_t { Imported, Invalid, Full, Storage, Unconfirmed, Cartridge, Several, Empty };
enum class PinchCardSpace : std::uint8_t { Unknown = 253, Blank = 254, Unavailable = 255 };
PinchCardImport pinch_create_card(PinchText profile, std::uint64_t serial, std::uint8_t *number);
PinchCardImport pinch_import_card(PinchText profile, PinchText source, std::uint8_t (*numbers)[4]);
PinchKeyChange pinch_game_port(PinchPlayer *, PinchText profile, std::size_t port, std::uint32_t mode, bool pak);
bool pinch_setup_load(PinchPlayer *, PinchText profile);
PinchKeyChange pinch_setup_save(PinchPlayer *, PinchText profile);
bool pinch_setup_reset(PinchPlayer *);
bool pinch_clear_controller_overrides(PinchPlayer *);
bool pinch_stick_load(PinchPlayer *, PinchText profile);
std::int32_t pinch_stick_value(const PinchPlayer *, std::size_t port, bool full);
PinchKeyChange pinch_stick_change(PinchPlayer *, PinchText profile, std::size_t port, std::uint8_t dead, std::uint8_t full);
bool pinch_pad_load(PinchPlayer *, PinchText profile);
std::int32_t pinch_pad_source(const PinchPlayer *, std::size_t port, std::size_t action);
PinchKeyChange pinch_pad_change(PinchPlayer *, PinchText profile, std::size_t port, bool reset, std::size_t action, std::uint8_t source);
bool pinch_keyboard_load(PinchText profile, PinchKeys *);
PinchKeyChange pinch_keyboard_change(PinchText profile, PinchKeys *, PinchKeyEdit, std::size_t index, std::uint8_t code);
bool pinch_toggle_load(PinchPlayer *, PinchText profile);
std::int32_t pinch_toggle_mask(const PinchPlayer *, std::size_t port);
PinchKeyChange pinch_toggle_change(PinchPlayer *, PinchText profile, std::size_t port, std::uint16_t mask);
struct PinchPullHealth {
    std::uint64_t requests;
    std::uint64_t lowAfterPull;
    std::uint64_t shortPulls;
    std::uint64_t missingFrames;
    std::uint64_t failedWrites;
    std::uint64_t failedWriteFrames;
    std::uint64_t trimmedFrames;
};
struct PinchQueueHealth {
    std::uint64_t queuedFrames;
    PinchPullHealth pulls;
};
struct PinchAudioHealth {
    std::uint64_t batches;
    std::uint64_t dryRestarts;
    std::uint64_t startupSilenceFrames;
    std::uint64_t recoverySilenceFrames;
    std::uint64_t droppedFrames;
    std::uint64_t peakFrames;
    std::uint64_t unavailableBatches;
    std::uint64_t lowAtStepStart;
};
struct PinchNativeCpu {
    std::uint64_t retired;
    std::uint64_t referenceRetired;
    std::uint64_t entries;
    std::uint64_t zeroRetirementEntries;
    std::uint64_t compiledRegions;
    std::uint64_t compiledBytes;
    std::uint64_t compilationNs;
    std::uint64_t reusedBlocks;
    std::uint64_t reusedRetired;
};

struct PinchPacingHealth {
    std::uint64_t requests;
    std::uint64_t lateRequests;
    std::uint64_t rebases;
    std::uint64_t maxLateNs;
    std::uint64_t workNs;
    std::uint64_t requestedWaitNs;
    std::uint64_t elapsedWaitNs;
};
struct PinchWorkerRun {
    std::uint64_t requests;
    std::uint64_t workOverPeriod;
    std::uint64_t workOverTwoPeriods;
    std::uint64_t workOverFourPeriods;
    std::uint64_t maxWorkNs;
    std::uint64_t maxWorkRequest;
    std::uint64_t lateRequests;
    std::uint64_t lateBursts;
    std::uint64_t consecutiveLate;
    std::uint64_t longestLateBurst;
    std::uint64_t maxLateNs;
    std::uint64_t maxLateRequest;
};
struct PinchInputSampling {
    std::uint64_t samples;
    std::uint64_t superseded;
    std::uint64_t lastRequest;
    std::uint64_t lastWaitNs;
    std::uint64_t maxWaitNs;
    std::uint64_t totalWaitNs;
};
struct PinchVulkanDevice {
    std::uint32_t apiVersion;
    std::uint32_t vendorId;
    std::uint32_t deviceId;
    std::uint32_t deviceType;
    std::uint32_t driverId;
    std::uint32_t driverVersion;
    bool rdramImported;
    std::uint32_t renderScale; // 0 without a renderer.
};
struct PinchPakNote {
    std::uint8_t game[4];
    std::uint8_t name[16];
    std::uint8_t extension[4];
    std::uint8_t blocks; // Zero for unused or unavailable slots.
};
// Bit 0 identifies cartridge progress, bits 1–4 identify numbered profile
// cards, bit 5 the cartridge clock, bit 6 the game's own card, and bit 7
// the file identifying that card's owner. Clock failures are non-blocking.
struct PinchWriteStatus {
    std::uint32_t full;
    std::uint32_t unconfirmed;
    std::uint32_t other;
};
struct PinchView {
    std::uint32_t phase;
    std::uint32_t pending;
    std::uint32_t problem;
    std::size_t menuCommandCount;
    const std::uint32_t *menuCommands;
    bool quitRequested;
    bool controllerPauseAvailable;
    bool saveBlocked;
    bool saveProgramming;
    std::uint64_t eepromWritesAccepted;
    std::uint64_t eepromWritesBusy;
    std::uint64_t eepromReadsBusy;
    bool bufferedEeprom;
    std::uint32_t conflicts;
    PinchWriteStatus writes;
    std::uint8_t saveDigest[32];
    bool audioUnavailable;
    PinchAudioHealth audioHealth;
    PinchPacingHealth pacingHealth;
    PinchWorkerRun workerRun;
    bool inputDigestEnabled;
    std::uint8_t inputDigest[32];
    PinchInputSampling keyboardSampling;
    PinchInputSampling gamepadSampling;
    bool nativeCpuEnabled;
    PinchNativeCpu nativeCpu;
    std::uint64_t windowGuestNs;
    std::uint64_t windowWorkNs;
    bool sustainedOverBudget;
    PinchVulkanDevice vulkan;
    bool frameChanged;
    bool pauseOnDisconnect;
    std::uint32_t requestedMemoryMiB; // 0 Auto, 4 standard, 8 Expansion Pak
    bool expansionActive;
    bool expansionConflict;
    PinchSaveDevice saveDevice;
    std::size_t saveBytes;
    bool saveHeaderHint;
    std::uint32_t presence[4];
    std::uint32_t gamePorts[4];
    std::uint32_t gamePaks[4];
    std::uint32_t missingSaveCard; // One-based controller number, or zero.
    std::uint32_t gameCardAvailable; // Whether this session can reinsert its own card.
    std::uint32_t cardRiskPort; // One-based controller with a pending save warning, or zero.
    bool cardNoteRisk;
    std::uint32_t autoPaks[4]; // Controller Pak uses the game's own card.
    std::uint32_t sessionPorts;
    std::uint32_t sessionPaks;
    std::uint32_t requestedPaks[4];
    std::uint8_t nextCardConflict[3]; // Card, first port, second port, or all zero.
    std::uint8_t cards[4]; // 0 none, 1–4 numbered, 5 the game's own card.
    std::uint8_t freePages[4]; // Free block count or PinchCardSpace status.
    std::uint8_t freeNotes[4]; // Free note slots when freePages is a count.
    PinchPakNote notes[4][16];
    std::uint32_t installedPaks[4];
    std::uint32_t gamepadRevision;
    std::uint32_t movingGamepadSticks;
    std::uint32_t missingGamepads;
    std::uint32_t reconnectPort;
    bool hasState;
    std::uint32_t stateResult;
    std::uint32_t pakResult;
    std::uint32_t recovery;
    std::uint32_t copyNumber;
    bool copyFailed;
    std::uint32_t copyTarget;
    std::uint64_t fields;
    std::uint64_t guestTicks;
    std::uint32_t picture;
    std::uint32_t width;
    std::uint32_t height;
    const std::uint8_t *rgba;
};
PinchPlayer *pinch_player_create(void *context, void (*frameReady)(void *));
void pinch_player_destroy(PinchPlayer *);
bool pinch_player_open(PinchPlayer *, PinchText path, PinchText profile, PinchText recovery,
                       bool startPaused, bool buffered, std::uint64_t cardSerial);
// The returned release label is static. Unknown cards return an empty label.
PinchText pinch_game_card_title(PinchText fileName);
bool pinch_player_recover_card(PinchPlayer *, PinchText profile, PinchText source);
bool pinch_player_select_game(PinchPlayer *, std::size_t row);
bool pinch_player_confirm_recovery(PinchPlayer *);
bool pinch_player_cancel_open(PinchPlayer *);
void pinch_player_archive_labels(const PinchPlayer *, void *context, void (*receive)(void *, PinchText));
void pinch_player_pause_on_disconnect(PinchPlayer *, bool enabled);
void pinch_player_memory_mib(PinchPlayer *, std::uint32_t mib);
void pinch_player_presence(PinchPlayer *, std::size_t port, std::uint32_t mode);
bool pinch_player_copy_saves(PinchPlayer *, PinchText folder, bool endAfterCopy);
bool pinch_player_export_saves(PinchPlayer *, PinchText folder, std::uint32_t target);
bool pinch_player_change_pak(PinchPlayer *, std::size_t port, std::uint32_t requested, std::size_t card);
void pinch_player_pak(PinchPlayer *, std::size_t port, std::uint32_t requested);
bool pinch_player_gamepad_name(const PinchPlayer *, std::size_t port, void *context, void (*receive)(void *, PinchText));
bool pinch_player_center_stick(PinchPlayer *, std::size_t port, std::uint32_t revision, bool reset);
bool pinch_player_begin_stick_travel(PinchPlayer *, std::size_t port, std::uint32_t revision);
std::uint8_t pinch_player_apply_stick_travel(PinchPlayer *, std::size_t port, std::uint32_t revision);
bool pinch_player_clear_stick_travel(PinchPlayer *, std::size_t port, std::uint32_t revision);
void pinch_player_cancel_stick_travel(PinchPlayer *);
bool pinch_player_has_stick_travel(const PinchPlayer *, std::size_t port);
bool pinch_player_has_left_stick(const PinchPlayer *, std::size_t port);
bool pinch_player_has_stick_center(const PinchPlayer *, std::size_t port);
bool pinch_player_swap_gamepads(PinchPlayer *, std::size_t first, std::size_t second, std::uint32_t revision, bool replace);
bool pinch_player_reconnect_gamepad(PinchPlayer *, std::int32_t port, std::uint32_t revision);
bool pinch_player_pause(PinchPlayer *);
bool pinch_player_resume(PinchPlayer *);
bool pinch_player_resume_for_paks(PinchPlayer *);
bool pinch_player_return(PinchPlayer *, bool discardProgramming);
bool pinch_player_capture_state(PinchPlayer *);
bool pinch_player_load_state(PinchPlayer *);
bool pinch_player_restart(PinchPlayer *);
void pinch_player_keys(PinchPlayer *, std::uint32_t keys, bool active, bool windowFocused);
PinchQueueHealth pinch_player_audio_queue(const PinchPlayer *);
void pinch_player_poll(PinchPlayer *, bool serviceIo, void *context, void (*receive)(void *, const PinchView *));
}
