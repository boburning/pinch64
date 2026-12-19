// SPDX-License-Identifier: GPL-3.0-or-later

#include "player.h"

#include <QCoreApplication>
#include <QCryptographicHash>
#include <QDir>
#include <QDir>
#include <QDropEvent>
#include <QFile>
#include <QFileInfo>
#include <QGuiApplication>
#include <QJsonArray>
#include <QJsonDocument>
#include <QJsonObject>
#include <QKeyEvent>
#include <QLocale>
#include <QMetaEnum>
#include <QMimeData>
#include <QQuickWindow>
#include <QRandomGenerator>
#include <QSGImageNode>
#include <QSGRendererInterface>
#include <QSysInfo>
#include <QTemporaryFile>
#include <QtEnvironmentVariables>
#include <algorithm>
#include <array>
#include <cstring>
#include <filesystem>
#include <system_error>
#include <utility>
#include <vector>

#ifdef Q_OS_LINUX
#include <QAbstractNativeEventFilter>
#include <bitset>
#include <cstdlib>
#include <optional>
#include <xcb/xcb.h>
#endif

void configurePlayerWindowUpdates()
{
#ifdef Q_OS_WIN
    // Qt 6.12.1 can stop delivering window updates when DXGI's
    // WaitForVBlank keeps returning immediately. Use Qt's update timer
    // while leaving the swap interval and explicit overrides alone.
    constexpr auto setting = "QT_D3D_NO_VBLANK_THREAD";
    if (!qEnvironmentVariableIsSet(setting) && !qputenv(setting, "1"))
        qWarning("Could not select timer-based Qt window updates");
#endif
}

bool installPluralForms(QTranslator &translator)
{
    return translator.load(QStringLiteral(":/i18n/pinch64_en.qm"))
        && QCoreApplication::installTranslator(&translator);
}

namespace {
enum Problem : std::uint32_t {
    NoProblem, ReadGame, Boot, Renderer, GameStopped, ReadSave, WriteSave, GameInUse, Worker,
    ReadControllerPak, ControllerPakInUse, ReadArchive, UnsupportedArchive, ArchiveLimit,
    ArchiveNoGame, ArchiveChanged, OptionalExpansionRenderer, UnmatchedSave, SaveSize,
    MissingCard, CardConflict, UnreadableCardBinding, BufferedEepromUnavailable, GameCardUnavailable,
    MissingSaveWithHistory, MissingCardWithHistory
};

PinchText borrowed(const QByteArray &text)
{
    return {reinterpret_cast<const std::uint8_t *>(text.constData()), std::size_t(text.size())};
}

struct FrameNode : QSGNode {
    explicit FrameNode(QQuickWindow *window) : image(window->createImageNode())
    {
        image->setOwnsTexture(true);
        image->setFiltering(QSGTexture::Linear);
        appendChildNode(image);
    }

    QSGImageNode *image;
    quint64 revision = 0;
};
}

PlayerModel::PlayerModel(QString profile, QString brand)
    : m_player(pinch_player_create(this, &PlayerModel::scheduleFrame), pinch_player_destroy),
      m_keyboard(profile), m_profile(std::move(profile)), m_brand(std::move(brand))
{
    if (m_player) {
        QStringList warnings;
        if (!pinch_stick_load(m_player.get(), borrowed(m_profile.toUtf8())))
            warnings.append(tr("Using default stick settings. Check sticks.bin in the profile folder."));
        if (!pinch_pad_load(m_player.get(), borrowed(m_profile.toUtf8())))
            warnings.append(tr("Using default buttons. Check gamepads.bin in the profile folder."));
        if (!pinch_toggle_load(m_player.get(), borrowed(m_profile.toUtf8())))
            m_toggleWarning = tr("No buttons toggle. Check toggles.bin in the profile folder.");
        m_padWarning = warnings.join(QLatin1Char(' '));
        if (!pinch_setup_load(m_player.get(), borrowed(m_profile.toUtf8())))
            m_setupWarning = tr("Couldn’t read game setup. Check setup.bin in the profile folder and restart before saving defaults.");
        poll(false);
    }
    m_poll.setTimerType(Qt::PreciseTimer);
    connect(&m_poll, &QTimer::timeout, this, [this] { poll(true); });
}

PlayerModel::~PlayerModel()
{
    // Join the worker before it can outlive the context for queued Qt calls.
    m_player.reset();
}

void PlayerModel::scheduleFrame(void *context) noexcept
{
    auto *self = static_cast<PlayerModel *>(context);
    // There is one latest-frame slot and at most one waiting GUI call.
    if (self->m_frameQueued.exchange(true))
        return;
    QMetaObject::invokeMethod(self, [self] {
        // Clear before reading to give a later publication its own wakeup.
        self->m_frameQueued = false;
        self->poll(false);
    }, Qt::QueuedConnection);
}

QString PlayerModel::diagnosticReport(QQuickWindow *window) const
{
    static constexpr std::array problems{
        "none", "read_game", "boot", "renderer", "game_stopped",
        "read_save", "write_save", "game_in_use", "worker", "read_controller_pak", "controller_pak_in_use",
        "read_archive", "unsupported_archive", "content_limit", "archive_no_game", "archive_changed", "renderer",
        "unmatched_save", "save_size", "missing_card", "card_conflict", "unreadable_card_binding",
        "buffered_eeprom_unavailable", "game_card_unavailable",
        "missing_save_with_history", "missing_card_with_history"
    };
    static_assert(problems.size() == MissingCardWithHistory + 1);

    // Hash only on the first report. A player update can replace the
    // launch path while this process still runs the previous build.
    static const auto buildHash = []() -> QJsonValue {
#ifdef Q_OS_LINUX
        QFile executable(QStringLiteral("/proc/self/exe"));
#else
        QFile executable(QCoreApplication::applicationFilePath());
#endif
        QCryptographicHash hash(QCryptographicHash::Sha256);
        if (!executable.open(QIODevice::ReadOnly) || !hash.addData(&executable)
            || executable.error() != QFileDevice::NoError)
            return QJsonValue::Null;
        return QString::fromLatin1(hash.result().toHex());
    }();

    const auto *renderer = window && window->isSceneGraphInitialized()
        ? window->rendererInterface() : nullptr;
    const auto graphicsApi = renderer ? renderer->graphicsApi() : QSGRendererInterface::Unknown;
    static constexpr std::array graphicsNames{
        "unavailable", "software", "openvg", "opengl", "direct3d11",
        "vulkan", "metal", "null", "direct3d12"
    };

    const auto issue = m_view.problem == NoProblem && saveBlocked()
        ? static_cast<std::uint32_t>(WriteSave) : m_view.problem;
    const QJsonObject build{
        {QStringLiteral("executable_sha256"), buildHash},
        {QStringLiteral("qt_runtime"), QString::fromLatin1(qVersion())},
        {QStringLiteral("architecture"), QSysInfo::currentCpuArchitecture()},
    };
    QJsonObject backend{
        {QStringLiteral("window_system"), QGuiApplication::platformName()},
        {QStringLiteral("qt_graphics"), QString::fromLatin1(
            std::size_t(graphicsApi) < graphicsNames.size() ? graphicsNames[graphicsApi] : "unknown")},
        {QStringLiteral("configured_guest_renderer"), QStringLiteral("parallel-rdp-vulkan")},
    };
    const auto &device = m_view.vulkan;
    if (device.apiVersion) {
        // VkPhysicalDeviceType is independent of the Qt scene graph API.
        static constexpr std::array deviceTypes{
            "other", "integrated_gpu", "discrete_gpu", "virtual_gpu", "cpu"
        };
        backend.insert(QStringLiteral("guest_vulkan"), QJsonObject{
            {QStringLiteral("api_version"), qint64(device.apiVersion)},
            {QStringLiteral("vendor_id"), qint64(device.vendorId)},
            {QStringLiteral("device_id"), qint64(device.deviceId)},
            {QStringLiteral("device_type"), QString::fromLatin1(
                device.deviceType < deviceTypes.size() ? deviceTypes[device.deviceType] : "unknown")},
            {QStringLiteral("driver_id"), qint64(device.driverId)},
            {QStringLiteral("driver_version"), qint64(device.driverVersion)},
            {QStringLiteral("rdram"), device.rdramImported ? QStringLiteral("imported") : QStringLiteral("mirrored")},
        });
    }
    const auto accessories = [](const QList<int> &paks) {
        QJsonArray names;
        for (int pak : paks)
            names.append(QString::fromLatin1(QMetaEnum::fromType<PakChoice>().valueToKey(pak)));
        return names;
    };
    QJsonArray modes;
    for (int mode : presence())
        modes.append(QString::fromLatin1(QMetaEnum::fromType<Presence>().valueToKey(mode)));
    QJsonObject session{
        {QStringLiteral("controller_modes"), modes},
        {QStringLiteral("requested_paks"), accessories(requestedPaks())},
        {QStringLiteral("phase"), QString::fromLatin1(QMetaEnum::fromType<Phase>().valueToKey(phase()))},
        {QStringLiteral("requested_memory_mib"), requestedMemoryMiB() ? QJsonValue(requestedMemoryMiB()) : QJsonValue(QJsonValue::Null)},
        {QStringLiteral("requested_controller_pak"), requestedPaks().first() == ControllerPak},
        {QStringLiteral("requested_rumble_pak"), requestedPaks().first() == RumblePak},
        {QStringLiteral("save_blocked"), saveBlocked()},
        {QStringLiteral("primary_controller_pause"), controllerPauseAvailable()},
    };
    if (phase() != Home) {
        QJsonObject failures;
        const auto record = [&](std::uint32_t mask, const QString &reason) {
            if (mask & 1u)
                failures.insert(QStringLiteral("cartridge"), reason);
            for (int card = 1; card <= 4; ++card) {
                if (mask & (1u << card))
                    failures.insert(QStringLiteral("card_%1").arg(card), reason);
            }
            if (mask & ClockBit)
                failures.insert(QStringLiteral("cartridge_clock"), reason);
            if (mask & GameCardBit)
                failures.insert(QStringLiteral("game_card"), reason);
            if (mask & GameCardOwnerBit)
                failures.insert(QStringLiteral("game_card_owner"), reason);
        };
        record(m_view.conflicts, QStringLiteral("conflict"));
        record(m_view.writes.full, QStringLiteral("storage_full"));
        record(m_view.writes.unconfirmed, QStringLiteral("replacement_unconfirmed"));
        record(m_view.writes.other, QStringLiteral("write_failed"));
        if (!failures.isEmpty())
            session.insert(QStringLiteral("save_failures"), failures);

        if (m_view.saveDevice == PinchSaveDevice::Eeprom) {
            QJsonObject activity{
                {QStringLiteral("writes_accepted"), qint64(m_view.eepromWritesAccepted)},
                {QStringLiteral("writes_busy"), qint64(m_view.eepromWritesBusy)},
                {QStringLiteral("reads_busy"), qint64(m_view.eepromReadsBusy)},
            };
            if (bufferedEeprom())
                activity.insert(QStringLiteral("buffered"), true);
            session.insert(QStringLiteral("eeprom_activity"), activity);
        }

        const auto &audio = m_view.audioHealth;
        session.insert(QStringLiteral("audio_producer"), QJsonObject{
            {QStringLiteral("batches"), qint64(audio.batches)},
            {QStringLiteral("dry_restarts"), qint64(audio.dryRestarts)},
            {QStringLiteral("startup_silence_frames"), qint64(audio.startupSilenceFrames)},
            {QStringLiteral("recovery_silence_frames"), qint64(audio.recoverySilenceFrames)},
            {QStringLiteral("dropped_frames"), qint64(audio.droppedFrames)},
            {QStringLiteral("peak_queued_frames"), qint64(audio.peakFrames)},
            {QStringLiteral("unavailable_batches"), qint64(audio.unavailableBatches)},
        });
        const auto queue = pinch_player_audio_queue(m_player.get());
        session.insert(QStringLiteral("audio_callback"), QJsonObject{
            {QStringLiteral("queued_frames"), qint64(queue.queuedFrames)},
            {QStringLiteral("requests"), qint64(queue.pulls.requests)},
            {QStringLiteral("low_after_pull"), qint64(queue.pulls.lowAfterPull)},
            {QStringLiteral("short_pulls"), qint64(queue.pulls.shortPulls)},
            {QStringLiteral("missing_frames"), qint64(queue.pulls.missingFrames)},
            {QStringLiteral("failed_writes"), qint64(queue.pulls.failedWrites)},
            {QStringLiteral("failed_write_frames"), qint64(queue.pulls.failedWriteFrames)},
            {QStringLiteral("trimmed_frames"), qint64(queue.pulls.trimmedFrames)},
            {QStringLiteral("low_at_step_start"), qint64(audio.lowAtStepStart)},
        });
        const auto &cpu = m_view.nativeCpu;
        if (m_view.nativeCpuEnabled) {
            session.insert(QStringLiteral("native_cpu"), QJsonObject{
                {QStringLiteral("native_retired"), qint64(cpu.retired)},
                {QStringLiteral("reference_retired"), qint64(cpu.referenceRetired)},
                {QStringLiteral("entries"), qint64(cpu.entries)},
                {QStringLiteral("zero_retirement_entries"), qint64(cpu.zeroRetirementEntries)},
                {QStringLiteral("compiled_regions"), qint64(cpu.compiledRegions)},
                {QStringLiteral("compiled_bytes"), qint64(cpu.compiledBytes)},
                {QStringLiteral("compilation_ns"), qint64(cpu.compilationNs)},
                {QStringLiteral("reused_blocks"), qint64(cpu.reusedBlocks)},
                {QStringLiteral("reused_retired"), qint64(cpu.reusedRetired)},
            });
        }
        if (m_view.inputDigestEnabled) {
            const QByteArray digest(reinterpret_cast<const char *>(m_view.inputDigest), 32);
            session.insert(QStringLiteral("input_sha256"), QString::fromLatin1(digest.toHex()));
        }
        const auto &pacing = m_view.pacingHealth;
        session.insert(QStringLiteral("worker_pacing"), QJsonObject{
            {QStringLiteral("requests"), qint64(pacing.requests)},
            {QStringLiteral("guest_ticks"), qint64(m_view.guestTicks)},
            {QStringLiteral("late_requests"), qint64(pacing.lateRequests)},
            {QStringLiteral("rebases"), qint64(pacing.rebases)},
            {QStringLiteral("max_late_ns"), qint64(pacing.maxLateNs)},
            {QStringLiteral("work_ns"), qint64(pacing.workNs)},
            {QStringLiteral("requested_wait_ns"), qint64(pacing.requestedWaitNs)},
            {QStringLiteral("elapsed_wait_ns"), qint64(pacing.elapsedWaitNs)},
        });
        const auto &run = m_view.workerRun;
        if (run.requests != 0) {
            session.insert(QStringLiteral("worker_run"), QJsonObject{
                {QStringLiteral("requests"), qint64(run.requests)},
                {QStringLiteral("work_over_period"), qint64(run.workOverPeriod)},
                {QStringLiteral("work_over_two_periods"), qint64(run.workOverTwoPeriods)},
                {QStringLiteral("work_over_four_periods"), qint64(run.workOverFourPeriods)},
                {QStringLiteral("max_work_ns"), qint64(run.maxWorkNs)},
                {QStringLiteral("max_work_request"), qint64(run.maxWorkRequest)},
                {QStringLiteral("late_requests"), qint64(run.lateRequests)},
                {QStringLiteral("late_bursts"), qint64(run.lateBursts)},
                {QStringLiteral("consecutive_late"), qint64(run.consecutiveLate)},
                {QStringLiteral("longest_late_burst"), qint64(run.longestLateBurst)},
                {QStringLiteral("max_late_ns"), qint64(run.maxLateNs)},
                {QStringLiteral("max_late_request"), qint64(run.maxLateRequest)},
            });
        }
        const auto sampling = [](const PinchInputSampling &source) {
            return QJsonObject{
                {QStringLiteral("samples"), qint64(source.samples)},
                {QStringLiteral("superseded"), qint64(source.superseded)},
                {QStringLiteral("last_request"), qint64(source.lastRequest)},
                {QStringLiteral("last_wait_ns"), qint64(source.lastWaitNs)},
                {QStringLiteral("max_wait_ns"), qint64(source.maxWaitNs)},
                {QStringLiteral("total_wait_ns"), qint64(source.totalWaitNs)},
            };
        };
        session.insert(QStringLiteral("input_sampling"), QJsonObject{
            {QStringLiteral("keyboard"), sampling(m_view.keyboardSampling)},
            {QStringLiteral("gamepads"), sampling(m_view.gamepadSampling)},
        });
        if (m_view.windowGuestNs != 0) {
            session.insert(QStringLiteral("worker_window"), QJsonObject{
                {QStringLiteral("guest_ns"), qint64(m_view.windowGuestNs)},
                {QStringLiteral("work_ns"), qint64(m_view.windowWorkNs)},
                {QStringLiteral("sustained_over_budget"), m_view.sustainedOverBudget},
            });
        }
        // Native 1x is the only qualified scale and nothing changes live
        // (docs/GRAPHICS_STRATEGY.md), so no other setting is offered. The
        // 2x trial's development setting reports its own reason.
        const bool trialScale = m_view.vulkan.renderScale > 1;
        session.insert(QStringLiteral("picture_quality"), QJsonObject{
            {QStringLiteral("mode"), QStringLiteral("fixed")},
            {QStringLiteral("scale"), trialScale ? int(m_view.vulkan.renderScale) : 1},
            {QStringLiteral("reason"), trialScale ? QStringLiteral("development_setting")
                                                  : QStringLiteral("only_qualified_setting")},
            {QStringLiteral("limit"), m_view.sustainedOverBudget
                ? QJsonValue(QStringLiteral("no_picture_setting_helps")) : QJsonValue(QJsonValue::Null)},
        });
        static constexpr std::array pictures{"shown", "starting", "missing"};
        session.insert(QStringLiteral("first_picture"), QString::fromLatin1(pictures.at(m_view.picture)));
        session.insert(QStringLiteral("active_paks"), accessories(installedPaks()));
        session.insert(QStringLiteral("expansion_conflict"), expansionConflict());
        session.insert(QStringLiteral("active_memory_mib"), expansionActive() ? 8 : 4);
        session.insert(QStringLiteral("cartridge_save"), cartridgeSave());
        session.insert(QStringLiteral("active_controller_pak"), installedPaks().first() == ControllerPak);
        session.insert(QStringLiteral("active_rumble_pak"), installedPaks().first() == RumblePak);
        session.insert(QStringLiteral("temporary_state"), QString::fromLatin1(
            QMetaEnum::fromType<StateResult>().valueToKey(stateResult())));
    }
    if (m_view.saveDevice != PinchSaveDevice::Absent) {
        static constexpr std::array devices{"none", "eeprom", "sram", "flashram"};
        session.insert(QStringLiteral("save_board"), QJsonObject{
            {QStringLiteral("device"), QString::fromLatin1(devices[std::size_t(m_view.saveDevice)])},
            {QStringLiteral("bytes"), qint64(m_view.saveBytes)},
            {QStringLiteral("source"), m_view.saveHeaderHint ? QStringLiteral("header_hint") : QStringLiteral("homebrew")},
        });
    }
    const bool stateFailure = stateResult() == LoadFailed || stateResult() == RecoverRenderer
        || stateResult() == RestartFailed;
    auto failure = saveConflict() ? QStringLiteral("save_conflict")
        : stateResult() == RestartFailed ? QStringLiteral("restart_game")
        : stateFailure ? QStringLiteral("load_state") : QString::fromLatin1(
        issue < problems.size() ? problems[issue] : "unknown");

    // Recovery completes at Home, independently of in-game save failures.
    if (recoveryFailed()) {
        session.insert(QStringLiteral("recovery_target"), recoveringCard()
            ? QStringLiteral("controller_pak") : QStringLiteral("cartridge"));
        switch (m_view.recovery) {
        case InvalidCopy: failure = QStringLiteral("recovery_invalid_copy"); break;
        case Occupied: failure = QStringLiteral("recovery_occupied"); break;
        case Storage: failure = QStringLiteral("recovery_storage"); break;
        case Unconfirmed: failure = QStringLiteral("recovery_unconfirmed"); break;
        case InUse: failure = QStringLiteral("recovery_in_use"); break;
        case Changed: failure = QStringLiteral("recovery_changed"); break;
        default: failure = QStringLiteral("unknown"); break;
        }
    }

    return QString::fromUtf8(QJsonDocument(QJsonObject{
        {QStringLiteral("schema"), 1},
        {QStringLiteral("scope"), QStringLiteral("pinch64-qt-player")},
        {QStringLiteral("build"), build},
        {QStringLiteral("backend"), backend},
        {QStringLiteral("outcome"), issue == NoProblem && !stateFailure && !recoveryFailed() ? QStringLiteral("observed") : QStringLiteral("error")},
        {QStringLiteral("failure_category"), failure},
        {QStringLiteral("session"), session},
    }).toJson());
}

PlayerModel::ReportSave PlayerModel::saveDiagnostic(const QUrl &file, const QString &report) const
{
    if (!file.isLocalFile() || report.isEmpty())
        return ReportWriteError;
    QFileInfo destination(file.toLocalFile());
    if (destination.suffix().compare(QStringLiteral("json"), Qt::CaseInsensitive) != 0)
        return ReportNeedsJson;
    QTemporaryFile output(destination.absoluteDir().filePath(QStringLiteral(".pinch64-report-XXXXXX")));
    const auto bytes = report.toUtf8();
    if (!output.open() || output.write(bytes) != bytes.size() || !output.flush())
        return ReportWriteError;
    // Publish the complete file without replacing any existing destination.
#ifdef Q_OS_WIN
    if (output.rename(destination.absoluteFilePath())) {
        output.setAutoRemove(false);
        return ReportSaved;
    }
#else
    // Qt 6.12's Unix rename can fall through to a replacing rename if the
    // filesystem supports neither exclusive rename nor hard links.
    std::error_code error;
    std::filesystem::create_hard_link(
        output.filesystemFileName(), destination.filesystemAbsoluteFilePath(), error);
    if (!error)
        return ReportSaved;
#endif
    destination.refresh();
    return destination.exists() || destination.isSymLink() ? ReportAlreadyExists : ReportWriteError;
}

bool PlayerModel::returnFailed() const
{
    return m_view.problem == WriteSave;
}

QString PlayerModel::problem() const
{
    const auto &writes = m_view.writes;
    const auto session = sessionProblem();
    if (!(writes.full | writes.unconfirmed | writes.other))
        return session;

    const auto media = [](std::uint32_t mask) {
        QStringList names;
        if (mask & 1u)
            names << tr("Cartridge save");
        for (int card = 1; card <= 4; ++card) {
            if (mask & (1u << card))
                names << tr("Card %1").arg(card);
        }
        if (mask & ClockBit)
            names << tr("Cartridge clock");
        if (mask & GameCardBit)
            names << tr("This game’s card");
        if (mask & GameCardOwnerBit)
            names << tr("This game’s card owner file");
        return names.join(tr(", "));
    };
    QStringList lines;
    if (writes.full)
        lines << tr("%1 — Not enough space. Free space on the profile drive.").arg(media(writes.full));
    if (writes.unconfirmed)
        lines << tr("%1 — File replaced, but storage confirmation failed. Keep the drive connected.")
            .arg(media(writes.unconfirmed));
    if (writes.other)
        lines << tr("%1 — Save failed. Check the profile folder and drive.").arg(media(writes.other));
    if (!session.isEmpty())
        lines << session;
    if (clockOnly() && session.isEmpty())
        lines << clockNote();
    else if (!saveConflict()) {
        lines << (returnFailed()
            ? tr("Retry or choose Copy saves and end to keep progress elsewhere.")
            : tr("Use Copy saves to keep progress elsewhere."));
    }
    return lines.join(QLatin1Char('\n'));
}

QString PlayerModel::saveBoard() const
{
    QString device;
    switch (m_view.saveDevice) {
    case PinchSaveDevice::Absent:
        return tr("No cartridge save detected");
    case PinchSaveDevice::Eeprom:
        device = tr("EEPROM (%1 Kbit)").arg(m_view.saveBytes / 128);
        break;
    case PinchSaveDevice::Sram:
        device = tr("SRAM (%1 KiB)").arg(m_view.saveBytes / 1024);
        break;
    case PinchSaveDevice::FlashRam:
        device = tr("FlashRAM (%1 KiB)").arg(m_view.saveBytes / 1024);
        break;
    }
    return m_view.saveHeaderHint ? tr("%1 from a header hint").arg(device)
                                 : tr("%1 declared by the game").arg(device);
}

QString PlayerModel::savePath() const
{
    const QByteArray digest(reinterpret_cast<const char *>(m_view.saveDigest), 32);
    return QDir(m_profile).filePath(QStringLiteral("saves/%1.sav").arg(QString::fromLatin1(digest.toHex())));
}

QString PlayerModel::clockPath() const
{
    const QByteArray digest(reinterpret_cast<const char *>(m_view.saveDigest), 32);
    return QDir(m_profile).filePath(QStringLiteral("saves/%1.rtc").arg(QString::fromLatin1(digest.toHex())));
}

QString PlayerModel::gameCardPath(const QString &extension) const
{
    const QByteArray digest(reinterpret_cast<const char *>(m_view.saveDigest), 32);
    return QDir(m_profile).filePath(QStringLiteral("paks/%1.%2").arg(QString::fromLatin1(digest.toHex()), extension));
}

bool PlayerModel::clockOnly() const
{
    const auto &writes = m_view.writes;
    const auto all = m_view.conflicts | writes.full | writes.unconfirmed | writes.other;
    return all == ClockBit;
}

QString PlayerModel::clockNote() const
{
    return tr("You can keep playing or end the session. Only the clock’s state since its last save is at risk; "
              "Pinch64 keeps trying while you play and when the session ends.");
}

QString PlayerModel::clockConflict() const
{
    if (!(m_view.conflicts & ClockBit))
        return {};
    const auto message = tr("The cartridge clock file changed outside Pinch64, so Pinch64 kept it. To save "
                            "the clock here, move this file to a safe place.");
    const auto path = QDir::toNativeSeparators(clockPath());
    return clockOnly() ? QStringLiteral("%1\n%2\n%3").arg(message, path, clockNote())
                       : QStringLiteral("%1\n%2").arg(message, path);
}

QString PlayerModel::sessionProblem() const
{
    if (saveConflict()) {
        QStringList files;
        const QDir profile(m_profile);
        if (m_view.conflicts & 1u)
            files << savePath();
        for (int card = 1; card <= 4; ++card) {
            if (m_view.conflicts & (1u << card))
                files << profile.filePath(QStringLiteral("paks/controller-%1.mpk").arg(card));
        }
        if (m_view.conflicts & ClockBit)
            files << clockPath();
        if (m_view.conflicts & GameCardBit)
            files << gameCardPath(QStringLiteral("mpk"));

        QStringList messages;
        if (!files.isEmpty()) {
            const auto paths = QDir::toNativeSeparators(files.join(QLatin1Char('\n')));
            messages << (returnFailed()
                ? tr("Progress changed outside Pinch64. Choose Copy saves and end to keep this game’s progress "
                     "separately. To retry saving here, move these files to a safe place first.\n%1").arg(paths)
                : tr("Progress changed outside Pinch64. Your game is still open. To keep both versions, "
                     "move the following files to a safe place, then retry saving.\n%1").arg(paths));
        }
        if (m_view.conflicts & GameCardOwnerBit) {
            const auto ownerPath = QDir::toNativeSeparators(gameCardPath(QStringLiteral("owner")));
            messages << tr("This game’s card owner file changed or is missing. Restore the original owner file, then retry saving.\n%1")
                .arg(ownerPath);
            messages << (returnFailed()
                ? tr("Choose Copy saves and end to keep your progress separately.")
                : tr("To keep your progress separately, choose Retry save and end session, then Copy saves and end if saving is still blocked."));
        }
        return messages.join(QLatin1Char('\n'));
    }
    if (stateResult() == RecoverRenderer)
        return tr("Graphics stopped during loading. Open Game progress to recover your current game.");
    if (m_view.problem == GameCardUnavailable)
        return tr("This game’s card couldn’t be used safely. It may be missing, damaged, or in use. "
                  "End any other session using it or check the original card in the profile. "
                  "If the card is missing or note creation was interrupted, use Restore previous card "
                  "to select an earlier copy from its .mpk.previous folder. "
                  "Choose No accessory in Game setup to play without this card. "
                  "To use saves from a numbered card, choose Open paused with No accessory and insert that card in Paks.");
    if (stateResult() == RestartFailed)
        return tr("Graphics couldn’t start. End the session and open the game again.");
    switch (m_view.problem) {
    case NoProblem: return clockConflict();
    case ReadGame: return tr("Pinch64 couldn’t read this file. Check that it’s accessible, then choose it again.");
    case Boot: return tr("Pinch64 couldn’t start this cartridge. Try a supported N64 cartridge image or ZIP.");
    case ReadArchive: return tr("This ZIP is damaged or incomplete. Try another copy.");
    case UnsupportedArchive: return tr("Pinch64 can open standard ZIPs using Store or Deflate without a password.");
    case ArchiveLimit: return tr("This game file exceeded the loading limits. Try the original cartridge image or a smaller ZIP.");
    case ArchiveNoGame: return tr("This ZIP doesn’t contain a supported N64 cartridge image.");
    case ArchiveChanged: return tr("The ZIP or its selection changed while opening. Choose the ZIP again.");
    case OptionalExpansionRenderer:
        return tr("Graphics couldn’t start. Try Standard (4 MB) in Game setup or check your Vulkan graphics driver.");
    case Renderer:
        return tr("Graphics couldn’t start. Check that your graphics driver supports Vulkan, then try again.");
    case GameStopped: return tr("Pinch64 stopped running this cartridge. End this session to open another game.");
    case UnmatchedSave:
        return tr("A save exists, but Pinch64 detected no cartridge save hardware. Keep the file and try the version that saved it.\n%1")
            .arg(QDir::toNativeSeparators(savePath()));
    case SaveSize:
        return tr("This cartridge save has the wrong size. Expected %1 bytes for %2. If shorter, leave it in place and use Game setup → Import cartridge save… with a verified copy. "
                  "If larger, move it somewhere safe before importing. To start fresh, move the file and any .sav.previous folder.\n%3")
            .arg(m_view.saveBytes).arg(saveBoard(), QDir::toNativeSeparators(savePath()));
    case ReadSave: return tr("Pinch64 couldn’t read this game’s save or open its save folder. Check the folder before trying again.");
    case WriteSave: return clockConflict(); // Detailed storage or conflict guidance in problem().
    case GameInUse: return tr("This game is open in another Pinch64 window. End that session before opening it here.");
    case Worker: return tr("The player session is unavailable. Restart Pinch64 to try again.");
    case MissingSaveWithHistory:
        return tr("This game’s save is missing. Back up its .sav.previous folder in saves, then use Game setup → Import cartridge save… to restore a copy.");
    case MissingCardWithHistory:
        return tr("A numbered card is missing. Back up its .mpk.previous folder in paks, then use Game setup → Restore previous card… to restore a copy or choose No accessory.");
    case MissingCard:
        return tr("This game’s saved card is missing. Restore the original card or choose No accessory in Game setup, then change the game’s choice in Pause → Controllers.");
    case BufferedEepromUnavailable:
        return tr("Buffered EEPROM needs a homebrew game that declares 4 or 16 Kbit EEPROM. Use Open game for normal saves.");
    case UnreadableCardBinding:
        return tr("Pinch64 couldn’t read this game’s controller settings. To avoid using the wrong card, choose No accessory for each Controller Pak in Game setup or select Controller Pak again to use the card matching that port.");
    case CardConflict:
        return tr("Two controllers request the same card. Choose No accessory on one port in Game setup, then change the game’s choice in Pause → Controllers.");
    case ReadControllerPak:
        return tr("Pinch64 couldn’t read the Controller Pak. Check the profile folder or turn off the Pak in Game setup.");
    case ControllerPakInUse:
        return tr("The Controller Pak is in use in another window. End that session or turn off the Pak in Game setup.");
    default: return {};
    }
}

void PlayerModel::openGame(const QUrl &file)
{
    requestGame(file, {}, false);
}

void PlayerModel::openBuffered(const QUrl &file)
{
    requestGame(file, {}, true, true);
}

void PlayerModel::openPaused(const QUrl &file)
{
    requestGame(file, {}, true);
}

bool PlayerModel::recoverSave(const QUrl &game, const QUrl &source)
{
    if (!source.isLocalFile() || !source.host().isEmpty()
        || !game.isLocalFile() || !game.host().isEmpty())
        return false;
    const auto path = source.toLocalFile().toUtf8();
    return !path.isEmpty() && requestGame(game, path, false);
}

bool PlayerModel::recoverCard(const QUrl &source)
{
    if (!m_player || !source.isLocalFile() || !source.host().isEmpty())
        return false;
    const auto path = source.toLocalFile();
    if (path.isEmpty() || !pinch_player_recover_card(m_player.get(), borrowed(m_profile.toUtf8()),
                                                   borrowed(path.toUtf8())))
        return false;
    m_restoredCardName.clear();
    m_cardRecovery = true;
    m_foreignRecovery = false;
    m_recoverySourcePath = QDir::toNativeSeparators(path);
    request(true);
    emit statusChanged();
    return true;
}

bool PlayerModel::requestGame(const QUrl &file, const QByteArray &source, bool startPaused, bool buffered)
{
    if (!m_player || !file.isLocalFile())
        return false;
    const auto path = file.toLocalFile().toUtf8();
    const auto profile = m_profile.toUtf8();
    const auto cardSerial = QRandomGenerator::system()->generate64();
    if (!pinch_player_open(m_player.get(), borrowed(path), borrowed(profile), borrowed(source),
                           startPaused, buffered, cardSerial))
        return false;
    m_gameName = file.fileName();
    m_cardRecovery = false;
    m_recoverySourcePath = QDir::toNativeSeparators(QString::fromUtf8(source));
    // Another emulator's save, by the extensions foreign_profile in
    // crates/pinch64-qt/src/progress.rs converts.
    static const QStringList foreign{QStringLiteral("eep"), QStringLiteral("sra"), QStringLiteral("fla"),
                                     QStringLiteral("srm")};
    m_foreignRecovery = foreign.contains(QFileInfo(m_recoverySourcePath).suffix(), Qt::CaseInsensitive);
    emit openRequested();
    request(true);
    emit statusChanged();
    return true;
}

QUrl PlayerModel::profileCardFolder() const
{
    return QUrl::fromLocalFile(QDir(m_profile).absoluteFilePath(QStringLiteral("paks")));
}

QString PlayerModel::cardRecoveryFileName() const
{
    // Rust validates the source and the card binding before asking for confirmation.
    const QFileInfo source(m_recoverySourcePath);
    if (source.fileName().endsWith(QStringLiteral(".mpk")))
        return source.fileName();
    const auto folderName = source.dir().dirName();
    const auto suffix = QStringLiteral(".mpk.previous");
    return folderName.endsWith(suffix) ? folderName.chopped(suffix.size()) + QStringLiteral(".mpk")
                                       : QString{};
}

QString PlayerModel::recoveryCardName() const
{
    const auto fileName = cardRecoveryFileName();
    if (fileName.isEmpty())
        return {};
    const auto stem = QFileInfo(fileName).completeBaseName();
    const auto numbered = QStringLiteral("controller-");
    if (stem.startsWith(numbered))
        return tr("Card %1").arg(stem.sliced(numbered.size()));
    if (m_cardRecovery && (pending() == ConfirmingRecovery || m_view.recovery == Imported)) {
        const auto title = pinch_game_card_title(borrowed(fileName.toUtf8()));
        if (title.size)
            return tr("Game card for %1").arg(QString::fromUtf8(
                reinterpret_cast<const char *>(title.data), qsizetype(title.size)));
    }
    return tr("Game card");
}

QString PlayerModel::recoveryDestinationPath() const
{
    if (m_cardRecovery) {
        const auto fileName = cardRecoveryFileName();
        if (fileName.isEmpty())
            return {};
        return QDir::toNativeSeparators(QDir(profileCardFolder().toLocalFile()).filePath(fileName));
    }
    return QDir::toNativeSeparators(savePath());
}

QString PlayerModel::cardRecoveryFeedback() const
{
    switch (m_view.recovery) {
    case Imported:
        return tr("Previous Controller Pak restored. Reopen a game that uses this card to continue.\n%1").arg(m_restoredCardName);
    case InvalidCopy:
        return tr("Choose a .mpk with its matching complete.sha256 in a Pinch64-copy- folder or a .raw in this profile’s .mpk.previous folder. "
                  "A game card also needs its original game binding.");
    case Occupied:
        return tr("This card’s active file is invalid. Back it up and move it outside the profile before restoring a previous copy.");
    case InUse:
        return tr("This card is in use. End other sessions that use it and try again.");
    case Changed:
        return tr("The card, its binding or the selected copy changed after selection. "
                  "Choose Restore previous card… again to review the replacement.");
    case Storage:
        return tr("Couldn’t restore the Controller Pak. Check profile space and permissions.");
    case Unconfirmed:
        return tr("Pinch64 couldn’t confirm that the restored card was stored. Keep your copy and check the profile before playing.");
    default: return {};
    }
}

QString PlayerModel::recoveryFeedback() const
{
    if (m_cardRecovery)
        return cardRecoveryFeedback();
    switch (m_view.recovery) {
    case Imported: return tr("Cartridge save imported. Open the game to continue. Controller Paks are imported separately.");
    case InvalidCopy:
        if (recoveringForeignSave())
            return tr("This save doesn’t fit the chosen game. Choose the game it came from. A Mupen64Plus or Project64 .eep, .sra or .fla, or a RetroArch .srm, must hold the save type this game uses.");
        return tr("Choose the matching game and an unchanged save. Keep the .sav with complete.sha256 or the older complete file or the .raw in its original .sav.previous folder.");
    case Occupied:
        return tr("This game already has a file or folder at the save location. Close all players first. "
                  "For an incomplete save, leave it in place and choose a copy with complete.sha256 or a retained .raw file. Otherwise, back up the existing item and move it outside the profile before importing.\n%1")
            .arg(QDir::toNativeSeparators(savePath()));
    case InUse: return tr("This game’s save is in use. End other sessions and retry the import.");
    case Changed:
        return tr("The game or save files changed after selection. Choose Import cartridge save… again, "
                  "then select the save copy and game to review the replacement.");
    case Storage: return tr("Couldn’t import the cartridge save. Check profile space and permissions. Creating a missing save also requires hard link support.");
    case Unconfirmed:
        return tr("Pinch64 couldn’t confirm that the imported save was stored. Keep your copy and check the profile before playing.");
    default: return {};
    }
}

void PlayerModel::selectGame(int row)
{
    if (m_player && row >= 0 && row < m_archiveGames.size()
        && pinch_player_select_game(m_player.get(), std::size_t(row))) {
        m_gameName = m_archiveGames.at(row);
        emit statusChanged();
        request(true);
    }
}

void PlayerModel::confirmRecovery()
{
    request(m_player && pending() == ConfirmingRecovery && pinch_player_confirm_recovery(m_player.get()));
}

void PlayerModel::cancelOpen()
{
    request(m_player && pinch_player_cancel_open(m_player.get()));
}

QString PlayerModel::createCard()
{
    if (!m_player || pending() != None || (phase() != Home && phase() != Paused))
        return tr("Pause the game before creating a card.");
    if (phase() == Paused && saveBlocked())
        return tr("Resolve the save problem before creating a card.");
    std::uint8_t number = 0;
    const auto serial = QRandomGenerator::system()->generate64();
    switch (pinch_create_card(borrowed(m_profile.toUtf8()), serial, &number)) {
    case PinchCardImport::Imported:
        if (phase() == Paused)
            return tr("Created card %1. Choose Insert card %1 on an empty Pak slot.").arg(int(number));
        return tr("Created card %1. Choose Controller Pak on port %1. For another port, choose Open paused, then Paks.").arg(int(number));
    case PinchCardImport::Full:
        return tr("No unused card is available. Close other sessions or use another profile.");
    case PinchCardImport::Unconfirmed:
        return tr("Created card %1, but saving couldn’t be confirmed. Check the profile before trying again.").arg(int(number));
    case PinchCardImport::Cartridge:
    case PinchCardImport::Invalid:
    case PinchCardImport::Storage:
        break;
    }
    return tr("Couldn’t create a card. Check profile space, permissions and hard link support.");
}

QString PlayerModel::importCard(const QUrl &source)
{
    if (!m_player || phase() != Home || pending() != None)
        return tr("End the game before importing a card.");
    if (!source.isLocalFile() || !source.host().isEmpty())
        return tr("Choose a local Controller Pak file.");
    std::uint8_t numbers[4] = {};
    const auto path = source.toLocalFile().toUtf8();
    const auto result = pinch_import_card(borrowed(m_profile.toUtf8()), borrowed(path), &numbers);
    // A Mupen64Plus .mpk or RetroArch .srm has a card per controller.
    QStringList copied;
    if (result != PinchCardImport::Imported) {
        for (int port = 0; port < 4; ++port) {
            if (numbers[port] != 0)
                copied << tr("controller %1’s card to card %2").arg(port + 1).arg(int(numbers[port]));
        }
    }
    const QString list = QLocale().createSeparatedList(copied);
    const QString done = copied.isEmpty() ? QString() : tr("Copied %1. ").arg(list);
    const std::uint8_t number = numbers[0];
    switch (result) {
    case PinchCardImport::Several:
        return tr("Copied %1. To assign a card, choose Open paused, then Paks.").arg(list);
    case PinchCardImport::Imported:
        if (number == GameCard)
            return tr("Restored this game’s card. Reopen with Auto on controller 1.");
        return tr("Copied to card %1. If this card is already assigned, reopen the game. To assign it, choose Open paused, then Paks.").arg(int(number));
    case PinchCardImport::Cartridge:
        return tr("This looks like a cartridge save. Choose Import cartridge save… for a recovery copy, or select a Controller Pak file.");
    case PinchCardImport::Invalid:
        return tr("Choose a separate 32 KiB raw Controller Pak file, a Mupen64Plus .mpk or a RetroArch .srm. Keep recovery files unchanged in their original folders. Check read access to the file and profile.");
    case PinchCardImport::Empty:
        return tr("The file’s Controller Paks hold no saves, so nothing was copied.");
    case PinchCardImport::Full:
        return done + tr("No unused card is available. Close other sessions or use another profile.");
    case PinchCardImport::Unconfirmed:
        if (number == GameCard)
            return tr("Restored this game’s card, but saving couldn’t be confirmed. Check the profile before trying again.");
        if (!copied.isEmpty())
            return tr("Copied %1, but saving the last card couldn’t be confirmed. Check the profile before trying again.").arg(list);
        return tr("Copied to card %1, but saving couldn’t be confirmed. Check the profile before trying again.").arg(int(number));
    case PinchCardImport::Storage:
        break;
    }
    return done + tr("Couldn’t import the card. Check profile space, permissions and hard link support.");
}

QString PlayerModel::saveSetup()
{
    if (m_player) {
        switch (pinch_setup_save(m_player.get(), borrowed(m_profile.toUtf8()))) {
        case PinchKeyChange::Saved: return tr("Saved as defaults for this profile.");
        case PinchKeyChange::Invalid: return tr("End the session before saving defaults.");
        case PinchKeyChange::Unsynced: return tr("Defaults changed, but saving couldn’t be confirmed. Try again.");
        case PinchKeyChange::Failed: break;
        }
    }
    return tr("Couldn’t save defaults. Check the profile folder and restart if another window changed them.");
}

void PlayerModel::resetSetup()
{
    if (m_player && pinch_setup_reset(m_player.get()))
        poll(false);
}

bool PlayerModel::clearControllerOverrides()
{
    if (!m_player || !pinch_clear_controller_overrides(m_player.get()))
        return false;
    poll(false);
    return true;
}

void PlayerModel::setPauseOnDisconnect(bool enabled)
{
    if (m_player) {
        pinch_player_pause_on_disconnect(m_player.get(), enabled);
        poll(false);
    }
}

void PlayerModel::setRequestedMemoryMiB(int requested)
{
    if (m_player) {
        pinch_player_memory_mib(m_player.get(), requested);
        poll(false);
    }
}

QList<int> PlayerModel::gamePorts() const
{
    return {std::begin(m_view.gamePorts), std::end(m_view.gamePorts)};
}

QString PlayerModel::nextCardConflict() const
{
    const auto &[card, first, second] = m_view.nextCardConflict;
    if (!card)
        return {};
    return tr("Card %1 is set for controllers %2 and %3. Change one Pak in Controllers before reopening.")
        .arg(int(card)).arg(int(first)).arg(int(second));
}

QList<int> PlayerModel::gamePaks() const
{
    return {std::begin(m_view.gamePaks), std::end(m_view.gamePaks)};
}

QList<int> PlayerModel::autoPaks() const
{
    return {std::begin(m_view.autoPaks), std::end(m_view.autoPaks)};
}

QString PlayerModel::saveGamePort(int port, int mode, bool pak)
{
    if (!m_player || port < 0 || port >= 4 || mode < 0 || mode == 5 || mode > (pak ? 9 : 3))
        return tr("Choose a valid controller and mode.");
    const auto result = pinch_game_port(m_player.get(), borrowed(m_profile.toUtf8()),
        std::size_t(port), std::uint32_t(mode), pak);
    poll(false);
    switch (result) {
    case PinchKeyChange::Saved: return {};
    case PinchKeyChange::Invalid: return tr("Pause the game before changing controllers.");
    case PinchKeyChange::Unsynced: return tr("Setting changed. Saving couldn’t be confirmed.");
    case PinchKeyChange::Failed:
        if (pak && mode >= 6)
            return tr("Setting unchanged. Check that this card has a saved file in your profile and reopen the game.");
        return tr("Setting unchanged. Check your profile and reopen the game.");
    }
    return tr("Couldn’t save this setting.");
}

QList<int> PlayerModel::presence() const
{
    return {std::begin(m_view.presence), std::end(m_view.presence)};
}

int PlayerModel::stickValue(int port, bool full) const
{
    return m_player && port >= 0 && port < 4
        ? pinch_stick_value(m_player.get(), std::size_t(port), full) : -1;
}

QString PlayerModel::changeStick(int port, int dead, int full)
{
    if (!m_player || port < 0 || port >= 4 || dead < 0 || dead > 127 || full < 0 || full > 127)
        return tr("Choose valid stick settings.");
    const auto result = pinch_stick_change(m_player.get(), borrowed(m_profile.toUtf8()),
        std::size_t(port), std::uint8_t(dead), std::uint8_t(full));
    switch (result) {
    case PinchKeyChange::Saved: return {};
    case PinchKeyChange::Invalid: return tr("Pause the game and choose valid stick settings.");
    case PinchKeyChange::Unsynced: return tr("The displayed stick settings are active. Saving couldn’t be confirmed.");
    case PinchKeyChange::Failed: return tr("Stick unchanged. Check the profile folder and any other open windows.");
    }
    return tr("Couldn’t change the stick.");
}

int PlayerModel::padSource(int port, int action) const
{
    return m_player && port >= 0 && action >= 0
        ? pinch_pad_source(m_player.get(), std::size_t(port), std::size_t(action)) : -1;
}

QString PlayerModel::bindPad(int port, int action, int source)
{
    return changePad(port, false, action, source);
}

QString PlayerModel::resetPad(int port)
{
    return changePad(port, true, 0, 0);
}

QString PlayerModel::changePad(int port, bool reset, int action, int source)
{
    if (!m_player || port < 0 || action < 0 || source < 0 || source > 16)
        return tr("Choose a valid controller and button.");
    const auto result = pinch_pad_change(m_player.get(), borrowed(m_profile.toUtf8()),
        std::size_t(port), reset, std::size_t(action), std::uint8_t(source));
    switch (result) {
    case PinchKeyChange::Saved: return {};
    case PinchKeyChange::Invalid: return tr("Pause the game and choose a valid button.");
    case PinchKeyChange::Unsynced: return tr("Buttons changed, but saving couldn’t be confirmed. Try again.");
    case PinchKeyChange::Failed: return tr("Buttons unchanged. Check the profile folder and any other open windows.");
    }
    return tr("Couldn’t change the buttons.");
}

void PlayerModel::setPresence(int port, Presence mode)
{
    if (m_player && port >= 0 && port < 4) {
        pinch_player_presence(m_player.get(), std::size_t(port), static_cast<std::uint32_t>(mode));
        poll(false);
    }
}

QList<int> PlayerModel::requestedPaks() const
{
    return {std::begin(m_view.requestedPaks), std::end(m_view.requestedPaks)};
}

QList<int> PlayerModel::cards() const
{
    return {std::begin(m_view.cards), std::end(m_view.cards)};
}

// Latin subset of the Controller Pak alphabet (libdragon mempak.c,
// 98154dafd5ac50e74ee09a5de1035d24a53f54f0). Never treat card data as markup.
template<std::size_t N>
static QString noteText(const std::uint8_t (&bytes)[N])
{
    static constexpr char alphabet[] = " 0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ!\"#`*+,-./:=?@";
    QString text;
    for (const auto byte : bytes) {
        if (!byte)
            break;
        if (byte >= 0x0f && byte <= 0x41)
            text += QLatin1Char(alphabet[byte - 0x0f]);
        else
            text += QChar::ReplacementCharacter;
    }
    return text.trimmed();
}

QVariantList PlayerModel::cardNotes() const
{
    QVariantList cards;
    for (std::size_t port = 0; port < std::size(m_view.notes); ++port) {
        QStringList notes;
        if (m_view.installedPaks[port] == ControllerPak) {
            for (const auto &note : m_view.notes[port]) {
                if (!note.blocks)
                    continue;
                auto name = noteText(note.name);
                if (name.isEmpty())
                    name = tr("Untitled");
                const auto extension = noteText(note.extension);
                if (!extension.isEmpty())
                    name += QLatin1Char('.') + extension;
                const QByteArray code(reinterpret_cast<const char *>(note.game), sizeof(note.game));
                const auto game = std::all_of(code.cbegin(), code.cend(), [](char c) {
                    return (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9');
                }) ? QString::fromLatin1(code) : QString::fromLatin1(code.toHex().toUpper());
                notes.append(tr("%1 · Game %2 · Blocks: %3").arg(name, game).arg(note.blocks));
            }
        }
        cards.append(QVariant::fromValue(notes));
    }
    return cards;
}

QStringList PlayerModel::cardSpace() const
{
    QStringList space;
    space.resize(std::size(m_view.freePages));
    for (qsizetype port = 0; port < space.size(); ++port) {
        if (m_view.installedPaks[port] != ControllerPak)
            continue;
        const int blocks = m_view.freePages[port];
        const int notes = m_view.freeNotes[port];
        switch (static_cast<PinchCardSpace>(m_view.freePages[port])) {
        case PinchCardSpace::Unavailable:
            break;
        case PinchCardSpace::Blank:
            space[port] = tr("Blank card. A game can format it for saving.");
            break;
        case PinchCardSpace::Unknown:
            space[port] = tr("Card space unknown. Use Copy saves in Pause before formatting the card in a game.");
            break;
        default:
            space[port] = blocks == 0 || notes == 0
                ? tr("Card full. Free blocks: %1. Free note slots: %2.").arg(blocks).arg(notes)
                : tr("Free blocks: %1. Free note slots: %2.").arg(blocks).arg(notes);
            break;
        }
    }
    return space;
}

QList<int> PlayerModel::installedPaks() const
{
    return {std::begin(m_view.installedPaks), std::end(m_view.installedPaks)};
}

void PlayerModel::setRequestedPak(int port, PakChoice requested)
{
    if (m_player && port >= 0 && port < 4) {
        pinch_player_pak(m_player.get(), std::size_t(port), static_cast<std::uint32_t>(requested));
        poll(false);
    }
}

bool PlayerModel::copySaves(const QUrl &folder, bool endAfterCopy)
{
    if (!m_player || !folder.isLocalFile() || !folder.host().isEmpty())
        return false;
    const auto path = folder.toLocalFile().toUtf8();
    if (!pinch_player_copy_saves(m_player.get(), borrowed(path), endAfterCopy))
        return false;
    request(true);
    return true;
}

bool PlayerModel::exportSaves(const QUrl &folder, int target)
{
    if (!m_player || !folder.isLocalFile() || !folder.host().isEmpty() || target < 1 || target > 3)
        return false;
    const auto path = folder.toLocalFile().toUtf8();
    if (!pinch_player_export_saves(m_player.get(), borrowed(path), std::uint32_t(target)))
        return false;
    request(true);
    return true;
}

QString PlayerModel::copyFeedback() const
{
    if (m_view.copyTarget != 0) {
        static const char *const emulators[] = {"Mupen64Plus", "Project64", "RetroArch"};
        const auto emulator = QString::fromLatin1(emulators[(m_view.copyTarget - 1) % 3]);
        if (m_view.copyFailed)
            return tr("The export couldn’t be completed. %1 may have no place for this game’s save, or the folder isn’t writable.").arg(emulator);
        if (m_view.copyNumber)
            return tr("Exported for %1 in Pinch64-for-%1-%2. Rename the files to the names %1 uses for this game if they differ. This does not change your profile saves.").arg(emulator).arg(m_view.copyNumber);
        return {};
    }
    if (m_view.copyFailed)
        return tr("The copy couldn’t be completed. Choose another writable folder and try again.");
    if (m_view.copyNumber && phase() == Home)
        return tr("Session ended. Latest progress is in Pinch64-copy-%1 in your chosen folder. Opening the game still uses the profile saves.").arg(m_view.copyNumber);
    if (m_view.copyNumber)
        return tr("Saved a copy in Pinch64-copy-%1. This does not change your profile saves.").arg(m_view.copyNumber);
    return {};
}

void PlayerModel::changePak(int port, PakChoice choice, int card)
{
    const bool numberedCard = card >= 0 && card < 4;
    const bool ownCard = card == GameCard - 1 && port == 0 && choice == ControllerPak && gameCardAvailable();
    if (m_player && port >= 0 && port < 4 && (numberedCard || ownCard))
        request(pinch_player_change_pak(m_player.get(), std::size_t(port), static_cast<std::uint32_t>(choice),
                                        std::size_t(card)));
}

enum class PakResult : std::uint32_t { Idle, Removed, Inserted, Busy, Unavailable, SavePendingPak, Locked, Unreadable, BusIdle };

bool PlayerModel::pakBusy() const
{
    return PakResult(m_view.pakResult) == PakResult::Busy;
}

QString PlayerModel::pakFeedback() const
{
    const auto result = PakResult(m_view.pakResult);
    const int port = cardRiskPort();
    if (port && (result == PakResult::Inserted || result == PakResult::Removed || result == PakResult::Busy)) {
        return tr("The game may erase saves on Card %1 on controller %2. Close Paks to review the warning.")
            .arg(cards().value(port - 1)).arg(port);
    }
    switch (result) {
    case PakResult::Removed:
        return guestTicks() == 0 ? tr("Pak removed. You can insert another Pak before starting the game.")
                                 : tr("Pak removed. Resume so the game can detect the empty slot.");
    case PakResult::Inserted: return tr("Pak inserted. Resume to use it.");
    case PakResult::Busy: return tr("Controller busy. Resume until idle runs briefly, then pauses. Open Paks again to retry.");
    case PakResult::BusIdle: return tr("Controller idle. Try the Pak change again.");
    case PakResult::Unavailable: return tr("This slot can’t accept that change. Remove its current Pak first.");
    case PakResult::SavePendingPak: return tr("Check the pause menu for save recovery steps before changing Paks.");
    case PakResult::Locked: return tr("Another game is using this card. End that session and try again.");
    case PakResult::Unreadable: return tr("This card couldn’t be opened safely. Check the card file and profile folder.");
    default: return {};
    }
}

void PlayerModel::pause()
{
    request(m_player && pinch_player_pause(m_player.get()));
}

void PlayerModel::resumeForPaks()
{
    request(m_player && pinch_player_resume_for_paks(m_player.get()));
}

void PlayerModel::resume()
{
    request(m_player && pinch_player_resume(m_player.get()));
}

void PlayerModel::endSession()
{
    request(m_player && pinch_player_return(m_player.get(), false));
}

void PlayerModel::endDuringSave()
{
    request(m_player && pinch_player_return(m_player.get(), true));
}

QStringList PlayerModel::gamepadNames() const
{
    QStringList names;
    for (std::size_t port = 0; port < 4; ++port) {
        QString name;
        const bool connected = m_player && pinch_player_gamepad_name(m_player.get(), port, &name,
            [](void *context, PinchText text) {
                *static_cast<QString *>(context) = QString::fromUtf8(
                    reinterpret_cast<const char *>(text.data), qsizetype(text.size));
            });
        names.append(connected && name.isEmpty() ? tr("Gamepad") : name);
    }
    return names;
}

QString PlayerModel::beginStickTravel(int port, quint32 revision)
{
    if (!m_player || port < 0)
        return tr("Select the controller again.");
    const auto result = pinch_player_begin_stick_travel(m_player.get(), std::size_t(port), revision);
    ++m_requestGeneration;
    poll(true);
    if (!result)
        return tr("Check the gamepad connection and select the controller again.");
    return {};
}

QString PlayerModel::applyStickTravel(int port, quint32 revision)
{
    if (!m_player || port < 0)
        return tr("Select the controller again.");
    const auto result = pinch_player_apply_stick_travel(m_player.get(), std::size_t(port), revision);
    ++m_requestGeneration;
    poll(true);
    if (result == 255)
        return tr("Check the gamepad connection and select the controller again.");
    if (result) {
        QStringList missing;
        if (result & 1)
            missing << tr("left");
        if (result & 2)
            missing << tr("right");
        if (result & 4)
            missing << tr("down");
        if (result & 8)
            missing << tr("up");
        return tr("Move the stick farther %1, then apply again.").arg(missing.join(QStringLiteral(", ")));
    }
    return {};
}

QString PlayerModel::clearStickTravel(int port, quint32 revision)
{
    if (!m_player || port < 0)
        return tr("Select the controller again.");
    const auto result = pinch_player_clear_stick_travel(m_player.get(), std::size_t(port), revision);
    ++m_requestGeneration;
    poll(true);
    if (!result)
        return tr("Check the gamepad connection and select the controller again.");
    return {};
}

void PlayerModel::cancelStickTravel()
{
    if (m_player)
        pinch_player_cancel_stick_travel(m_player.get());
}

bool PlayerModel::hasStickTravel(int port) const
{
    return m_player && port >= 0 && pinch_player_has_stick_travel(m_player.get(), std::size_t(port));
}

bool PlayerModel::hasLeftStick(int port) const
{
    return m_player && port >= 0 && pinch_player_has_left_stick(m_player.get(), std::size_t(port));
}

bool PlayerModel::hasStickCenter(int port) const
{
    return m_player && port >= 0 && pinch_player_has_stick_center(m_player.get(), std::size_t(port));
}

QString PlayerModel::centerStick(int port, quint32 revision, bool reset)
{
    const bool accepted = m_player && port >= 0
        && pinch_player_center_stick(m_player.get(), std::size_t(port), revision, reset);
    ++m_requestGeneration;
    poll(true);
    if (!accepted)
        return reset ? tr("Check the gamepad connection and select the controller again.")
                     : tr("Release the left stick and try again. If the gamepad changed, select the controller again.");
    return {};
}

bool PlayerModel::swapGamepads(int first, int second, quint32 revision, bool replace)
{
    if (!m_player || first < 0 || second < 0)
        return false;
    const bool accepted = pinch_player_swap_gamepads(
        m_player.get(), std::size_t(first), std::size_t(second), revision, replace);
    // A stale choice can still have consumed hotplug updates.
    ++m_requestGeneration;
    poll(true);
    return accepted;
}

bool PlayerModel::reconnectGamepad(int port, quint32 revision)
{
    if (!m_player)
        return false;
    const bool accepted = pinch_player_reconnect_gamepad(m_player.get(), port, revision);
    ++m_requestGeneration;
    poll(false);
    return accepted;
}

void PlayerModel::captureState()
{
    request(m_player && pinch_player_capture_state(m_player.get()));
}

void PlayerModel::loadState()
{
    request(m_player && pinch_player_load_state(m_player.get()));
}

bool PlayerModel::restartGame()
{
    if (!m_player || phase() != Paused || pending() != None || saveBlocked())
        return false;
    if (!pinch_player_restart(m_player.get())) {
        poll(false);
        return false;
    }
    request(true);
    return true;
}

void PlayerModel::keys(std::uint32_t keys, bool active, bool windowFocused)
{
    if (m_player)
        pinch_player_keys(m_player.get(), keys, active && phase() == Playing && pending() == None, windowFocused);
}

void PlayerModel::request(bool accepted)
{
    if (accepted) {
        ++m_requestGeneration;
        m_poll.start(8);
        poll(true);
    }
}

void PlayerModel::poll(bool serviceIo)
{
    const auto old = m_view;
    struct PollResult {
        PlayerModel *player;
        std::vector<std::uint32_t> menuCommands;
    } result{this, {}};
    pinch_player_poll(m_player.get(), serviceIo, &result, [](void *context, const PinchView *view) {
        auto &result = *static_cast<PollResult *>(context);
        auto *self = result.player;
        self->m_view = *view;
        self->m_view.rgba = nullptr;
        self->m_view.menuCommands = nullptr;
        self->m_view.menuCommandCount = 0;
        if (view->menuCommandCount)
            result.menuCommands.assign(view->menuCommands, view->menuCommands + view->menuCommandCount);
        if (!view->frameChanged)
            return;
        if (!view->rgba) {
            self->m_frame = {};
            self->m_frameChanged = true;
            return;
        }
        // The source belongs to a completed renderer field. Copy before the
        // callback returns. The scene graph sees only Qt-owned image memory.
        self->m_frame = QImage(view->rgba, int(view->width), int(view->height),
                              qsizetype(view->width) * 4, QImage::Format_RGBA8888).copy();
        self->m_frameChanged = true;
    });
    const bool quit = m_view.quitRequested;
    const bool recoverySourceCleared = !selectingSave() && !m_recoverySourcePath.isEmpty();
    if (recoverySourceCleared) {
        // Keep only the display label for the completed card restore.
        if (m_cardRecovery && m_view.recovery == Imported)
            m_restoredCardName = recoveryCardName();
        m_recoverySourcePath.clear();
    }
    if (phase() == Home && pending() == None) {
        // SDL retains its signal handlers and controller assignments after
        // Return. Pump at low frequency until the next game request.
        if (m_poll.isActive() && m_poll.interval() != 250)
            m_poll.setInterval(250);
        if (!m_frame.isNull()) {
            m_frame = {};
            m_frameChanged = true;
        }
    }
    if (m_frameChanged) {
        m_frameChanged = false;
        emit frameChanged();
    }
    if (m_view.phase != old.phase)
        emit phaseChanged();
    if (m_view.pending != old.pending) {
        m_archiveGames.clear();
        if (pending() == Choosing) {
            pinch_player_archive_labels(m_player.get(), &m_archiveGames, [](void *context, PinchText text) {
                static_cast<QStringList *>(context)->append(QString::fromUtf8(
                    reinterpret_cast<const char *>(text.data), qsizetype(text.size)));
            });
        }
        emit pendingChanged();
    }
    if (m_view.gamepadRevision != old.gamepadRevision)
        emit gamepadsChanged();
    if (m_view.reconnectPort != old.reconnectPort)
        emit reconnectPortChanged();
    if (m_view.movingGamepadSticks != old.movingGamepadSticks)
        emit gamepadActivityChanged();
    if (recoverySourceCleared || m_view.recovery != old.recovery
        || (m_cardRecovery && m_view.pending != old.pending)
        || m_view.problem != old.problem || m_view.audioUnavailable != old.audioUnavailable
        || m_view.sustainedOverBudget != old.sustainedOverBudget
        || std::memcmp(m_view.saveDigest, old.saveDigest, sizeof m_view.saveDigest) != 0
        || m_view.bufferedEeprom != old.bufferedEeprom
        || eepromWriteRejected() != (old.eepromWritesBusy != 0)
        || m_view.saveProgramming != old.saveProgramming
        || m_view.saveBlocked != old.saveBlocked || m_view.conflicts != old.conflicts
        || m_view.writes.full != old.writes.full || m_view.writes.unconfirmed != old.writes.unconfirmed
        || m_view.writes.other != old.writes.other
        || m_view.controllerPauseAvailable != old.controllerPauseAvailable
        || m_view.pauseOnDisconnect != old.pauseOnDisconnect
        || m_view.requestedMemoryMiB != old.requestedMemoryMiB
        || m_view.expansionConflict != old.expansionConflict
        || m_view.expansionActive != old.expansionActive
        || m_view.saveDevice != old.saveDevice || m_view.saveBytes != old.saveBytes
        || m_view.saveHeaderHint != old.saveHeaderHint
        || m_view.sessionPorts != old.sessionPorts
        || m_view.sessionPaks != old.sessionPaks
        || m_view.missingSaveCard != old.missingSaveCard
        || m_view.cardRiskPort != old.cardRiskPort
        || m_view.cardNoteRisk != old.cardNoteRisk
        || m_view.gameCardAvailable != old.gameCardAvailable
        || !std::equal(std::begin(m_view.autoPaks), std::end(m_view.autoPaks), std::begin(old.autoPaks))
        || !std::equal(std::begin(m_view.gamePaks), std::end(m_view.gamePaks), std::begin(old.gamePaks))
        || !std::equal(std::begin(m_view.gamePorts), std::end(m_view.gamePorts), std::begin(old.gamePorts))
        || !std::equal(std::begin(m_view.presence), std::end(m_view.presence), std::begin(old.presence))
        || !std::equal(std::begin(m_view.requestedPaks), std::end(m_view.requestedPaks), std::begin(old.requestedPaks))
        || !std::equal(std::begin(m_view.nextCardConflict), std::end(m_view.nextCardConflict), std::begin(old.nextCardConflict))
        || !std::equal(std::begin(m_view.cards), std::end(m_view.cards), std::begin(old.cards))
        || !std::equal(std::begin(m_view.freePages), std::end(m_view.freePages), std::begin(old.freePages))
        || std::memcmp(m_view.notes, old.notes, sizeof(m_view.notes)) != 0
        || !std::equal(std::begin(m_view.freeNotes), std::end(m_view.freeNotes), std::begin(old.freeNotes))
        || !std::equal(std::begin(m_view.installedPaks), std::end(m_view.installedPaks), std::begin(old.installedPaks))
        || m_view.copyNumber != old.copyNumber || m_view.copyFailed != old.copyFailed
        || m_view.copyTarget != old.copyTarget
        || m_view.pakResult != old.pakResult
        || m_view.hasState != old.hasState || m_view.stateResult != old.stateResult)
        emit statusChanged();
    if (m_view.fields != old.fields || m_view.guestTicks != old.guestTicks
        || m_view.picture != old.picture)
        emit progressChanged();
    if (quit) {
        emit quitRequested();
        return;
    }
    const auto commandPhase = phase();
    const auto commandPending = pending();
    const auto commandGeneration = m_requestGeneration;
    for (auto command : result.menuCommands) {
        emit controllerCommand(static_cast<MenuCommand>(command));
        // A fast failed request can leave the phase and pending state unchanged.
        if (m_requestGeneration != commandGeneration || phase() != commandPhase
            || pending() != commandPending)
            break;
    }
}

QUrl PlayerModel::asset(const QString &relative) const
{
    if (m_brand.isEmpty())
        return {};
    const QString path = QDir(m_brand).absoluteFilePath(relative);
    return QFileInfo(path).isFile() ? QUrl::fromLocalFile(path) : QUrl{};
}

QUrl PlayerModel::lightWordmark() const { return asset(QStringLiteral("wordmarks/pinch64-flat.svg")); }
QUrl PlayerModel::darkWordmark() const { return asset(QStringLiteral("wordmarks/pinch64-flat-dark.svg")); }
QUrl PlayerModel::mascot() const { return asset(QStringLiteral("illustrations/mascot-384.png")); }

CartridgeDrop::CartridgeDrop(QQuickItem *parent) : QQuickItem(parent)
{
    connect(this, &QQuickItem::windowChanged, this, [this](QQuickWindow *window) {
        if (m_window)
            m_window->removeEventFilter(this);
        m_window = window;
        if (m_window)
            m_window->installEventFilter(this);
        setContainsDrag(false);
    });
}

void CartridgeDrop::setContainsDrag(bool containsDrag)
{
    if (m_containsDrag == containsDrag)
        return;
    m_containsDrag = containsDrag;
    emit containsDragChanged();
}

bool CartridgeDrop::eventFilter(QObject *watched, QEvent *event)
{
    if (watched != m_window)
        return false;
    if (event->type() == QEvent::DragLeave) {
        setContainsDrag(false);
        return false;
    }
    if (event->type() != QEvent::DragEnter && event->type() != QEvent::DragMove
        && event->type() != QEvent::Drop)
        return false;

    auto *drag = static_cast<QDropEvent *>(event);
    const bool inside = isVisible() && isEnabled() && m_player
        && contains(mapFromScene(drag->position()));
    if (!inside) {
        setContainsDrag(false);
        return false;
    }

    const auto urls = drag->mimeData()->urls();
    const bool canCopy = (drag->possibleActions() & Qt::CopyAction)
        && urls.size() == 1 && urls.constFirst().isLocalFile();
    const bool dropping = event->type() == QEvent::Drop;
    setContainsDrag(canCopy && !dropping);
    if (!canCopy) {
        drag->ignore();
        return true;
    }

    // The platform reports the original window event's action to the
    // source. Qt Quick's translated enter/move events may leave it as Move.
    drag->setDropAction(Qt::CopyAction);
    drag->accept();
    if (dropping)
        m_player->openGame(urls.constFirst());
    return true;
}

#ifdef Q_OS_LINUX
// Qt's XCB plugin delays focus loss and can cancel it on a quick return
// to this window. A key released in the other application is then lost.
class GameView::XcbFocusFilter final : public QObject, public QAbstractNativeEventFilter {
    enum class ReturnGuard { Normal, Cancelled, Fresh };

public:
    explicit XcbFocusFilter(GameView *view) : QObject(view), m_view(view)
    {
        qGuiApp->installNativeEventFilter(this);
    }

    // While a screen reader listens, Qt's AT-SPI bridge delivers a copy
    // of each key event without the X timestamp, up to its 100 ms reply
    // timeout later. Fall back to the latest native time for that key.
    // A screen reader can consume a key, so copies can't be
    // matched to native events one by one. If Qt missed the repeat flag
    // and another native repeat arrives between the two copies, a held
    // key can then pass as a new tap.
    quint32 eventTime(const QKeyEvent &event) const
    {
        if (event.timestamp())
            return quint32(event.timestamp());
        const auto scan = event.nativeScanCode();
        if (scan >= m_nativePress.size())
            return 0;
        return event.type() == QEvent::KeyPress ? m_nativePress[scan] : m_nativeRelease[scan];
    }

    bool beforeFirstPress(const QKeyEvent &event) const
    {
        const auto first = m_firstPress.constFind(event.nativeScanCode());
        if (first == m_firstPress.cend())
            return true;
        // Compare in the wrapping X clock and distinguish e.g. X from
        // Shift+X in the same ms. A shortcut or input method may have
        // consumed the first press.
        const auto elapsed = eventTime(event) - first->time;
        return elapsed > 0x7fff'ffff || (!elapsed && event.nativeModifiers() != first->state);
    }

    bool stalePress(const QKeyEvent &event)
    {
        const auto scan = event.nativeScanCode();
        if (!scan || scan >= m_stale.size() || !m_stale[scan])
            return false;
        if (beforeFirstPress(event))
            return true;
        m_stale.reset(scan);
        m_firstPress.remove(scan);
        return false;
    }

    ReturnGuard returnGuard(const QKeyEvent &key) const
    {
        // XCB can drain the whole batch before Qt checks any shortcut.
        const auto scan = key.nativeScanCode();
        if (!m_stale[scan])
            return ReturnGuard::Normal;
        if (beforeFirstPress(key))
            return ReturnGuard::Cancelled;
        const auto first = m_firstPress.constFind(scan);
        if (first->time != key.timestamp())
            return ReturnGuard::Normal;
        // Compare against the release preceding this press. Its own
        // release may already have arrived in the very same millisecond.
        if (!first->repeat)
            return ReturnGuard::Fresh;
        // Two taps can straddle FocusOut with no change of X time
        // between release and press. Require the old shortcut check
        // before recognizing the new one, even if both presses tie.
        for (const auto &tap : m_returns) {
            if (tap.scan == scan && tap.time == first->priorPress
                && tap.guard == ReturnGuard::Cancelled && !tap.token.isSharedWith(key.text()))
                return ReturnGuard::Fresh;
        }
        return ReturnGuard::Cancelled;
    }

    void rememberReturn(const QKeyEvent &key)
    {
        // XCB looks up a new string per press. Qt 6.12 shares its storage
        // between ShortcutOverride (before AT-SPI) and the untimed copy.
        // Keep only Return tokens, never typed text. Without that link
        // we still have the native time fallback.
        const auto token = key.text();
        if (!key.timestamp() || token != u'\r')
            return;
        const auto guard = returnGuard(key);
        // Drop consumed or delivered copies and reused tokens. Bound
        // storage even if an input filter retains every string.
        m_returns.removeIf([&](const auto &tap) {
            return tap.token.isDetached() || tap.token.isSharedWith(token);
        });
        if (m_returns.size() == 32)
            m_returns.removeFirst();
        m_returns.append({token, key.nativeScanCode(), quint32(key.timestamp()), guard});
    }

    // Only Home and Pause actions opt in. QML's KeyEvent lacks the X
    // timestamp and state needed to distinguish a queued press.
    bool eventFilter(QObject *, QEvent *event) override
    {
        const bool pressed = event->type() == QEvent::KeyPress;
        const bool shortcut = event->type() == QEvent::ShortcutOverride;
        if (!m_xcb || (!pressed && !shortcut && event->type() != QEvent::KeyRelease))
            return false;
        auto *key = static_cast<QKeyEvent *>(event);
        const auto scan = key->nativeScanCode();
        if (!scan || scan >= m_stale.size())
            return false;

        const bool enter = key->key() == Qt::Key_Return || key->key() == Qt::Key_Enter;
        if (shortcut) {
            if (enter)
                rememberReturn(*key);
            return false;
        }
        auto guard = ReturnGuard::Normal;
        if (pressed && enter && !key->timestamp()) {
            // A fresh native tap can arrive before the cancelled copy,
            // even when the listener consumes that fresh tap.
            for (const auto &tap : std::as_const(m_returns)) {
                if (tap.scan == scan && tap.token.isSharedWith(key->text())) {
                    guard = tap.guard;
                    break;
                }
            }
            if (guard == ReturnGuard::Cancelled) {
                key->accept();
                return true;
            }
        }
        // X11 repeats are release/press pairs with the same timestamp.
        // Qt can miss the pair when the press isn't queued yet.
        const auto time = eventTime(*key);
        if (pressed) {
            const bool repeat = guard != ReturnGuard::Fresh && scan == m_releaseScan
                && time == m_releaseTime;
            // The server may already be on the next tap. A distinct
            // press (including Tab or a modifier) confirms the release.
            const int pending = std::exchange(m_pendingKey, 0);
            if (pending && !repeat)
                emit m_view->finishMenuEnter(pending);
            if (!enter || (!stalePress(*key) && !repeat))
                return false;
        } else {
            if (!enter)
                return false;
            // Remember even a cancelled release. Its matching press
            // must never rearm the action.
            m_releaseScan = scan;
            m_releaseTime = time;
            m_pendingKey = 0;
            if (key->isAutoRepeat())
                return false;
            const auto down = stillDown(scan);
            if (!down)
                emit m_view->cancelMenuEnter();
            else if (*down)
                m_pendingKey = key->key();
            else
                return false;
        }
        key->accept();
        return true;
    }

    bool nativeEventFilter(const QByteArray &type, void *message, qintptr *) override
    {
        if (type != "xcb_generic_event_t")
            return false;
        const auto kind = *static_cast<const quint8 *>(message) & 0x7f;
        if (kind != XCB_FOCUS_OUT && kind != XCB_KEY_PRESS && kind != XCB_KEY_RELEASE)
            return false;
        m_xcb = true;
        const auto *window = m_view->window();
        if (!window || !window->handle())
            return false;
        if (kind != XCB_FOCUS_OUT) {
            // Key press and release events share one layout.
            const auto *key = static_cast<const xcb_key_press_event_t *>(message);
            if (key->event != window->winId())
                return false;
            const auto scan = key->detail;
            if (kind == XCB_KEY_RELEASE) {
                m_nativeRelease[scan] = key->time;
                m_releasedSinceFocus.set(scan);
                return false;
            }
            if (m_stale[scan]) {
                const bool repeat = m_nativeRelease[scan] == key->time;
                // A release after FocusOut makes a same-time press a
                // repeat. Only a press from before the switch can
                // disambiguate two taps. Return tokens never use time 0.
                const auto prior = m_releasedSinceFocus[scan] ? 0u : m_nativePress[scan];
                m_firstPress.tryEmplace(scan, Press{key->time, key->state, repeat, prior});
            }
            m_nativePress[scan] = key->time;
            return false;
        }
        const auto *event = static_cast<const xcb_focus_out_event_t *>(message);
        if (event->event != window->winId() || event->detail == XCB_NOTIFY_DETAIL_POINTER)
            return false;
        // Qt can still be queuing presses when we lose focus. Require
        // a fresh native press per X keycode before accepting it again.
        m_stale.set();
        m_releasedSinceFocus.reset();
        m_firstPress.clear();
        for (auto &tap : m_returns)
            tap.guard = ReturnGuard::Cancelled;
        m_pendingKey = 0;
        emit m_view->cancelMenuEnter();
        if (!m_view->m_heldKeys.isEmpty()) {
            m_view->m_heldKeys.clear();
            m_view->sendKeys();
        }
        return false;
    }

private:
    static std::optional<bool> stillDown(quint32 scan)
    {
#if QT_CONFIG(xcb)
        if (auto *x11 = qGuiApp->nativeInterface<QNativeInterface::QX11Application>()) {
            auto *connection = x11->connection();
            if (!connection)
                return false; // The offscreen plugin can expose an empty X11 interface.
            // Only an apparent Enter release on a menu action needs a
            // round trip. Never activate the action on a failed query.
            auto *reply = xcb_query_keymap_reply(connection, xcb_query_keymap(connection), nullptr);
            if (!reply)
                return std::nullopt;
            const bool down = reply->keys[scan / 8] & (1u << (scan % 8));
            std::free(reply);
            return down;
        }
#endif
        return false;
    }

    struct Press {
        quint32 time;
        quint16 state;
        bool repeat;
        quint32 priorPress;
    };
    struct MenuReturn {
        QString token;
        quint32 scan;
        quint32 time;
        ReturnGuard guard;
    };
    QList<MenuReturn> m_returns;
    GameView *m_view;
    bool m_xcb = false;
    int m_pendingKey = 0;
    quint32 m_releaseScan = 0;
    quint32 m_releaseTime = 0;
    std::bitset<256> m_stale;
    std::bitset<256> m_releasedSinceFocus;
    QHash<quint32, Press> m_firstPress;
    // The latest native time of each X keycode's press and release.
    std::array<quint32, 256> m_nativePress{};
    std::array<quint32, 256> m_nativeRelease{};
};
#endif

GameView::GameView(QQuickItem *parent) : QQuickItem(parent)
{
    setFlag(ItemHasContents);
#ifdef Q_OS_LINUX
    m_xcbFocus = new XcbFocusFilter(this);
#endif
    connect(this, &QQuickItem::activeFocusChanged, this, &GameView::sendKeys);
    connect(qGuiApp, &QGuiApplication::focusWindowChanged, this, &GameView::windowFocusChanged);
    connect(this, &QQuickItem::windowChanged, this, &GameView::windowFocusChanged);
    connect(this, &GameView::windowFocusChanged, this, &GameView::sendKeys);
}

void GameView::guardMenuEnter(QQuickItem *button)
{
#ifdef Q_OS_LINUX
    if (button)
        button->installEventFilter(m_xcbFocus);
#else
    Q_UNUSED(button);
#endif
}

void GameView::setPlayer(PlayerModel *player)
{
    if (m_player == player)
        return;
    if (m_player)
        disconnect(m_player, nullptr, this, nullptr);
    m_player = player;
    if (m_player) {
        connect(m_player, &PlayerModel::frameChanged, this, &GameView::stageFrame);
        connect(m_player, &PlayerModel::phaseChanged, this, &GameView::sendKeys);
        connect(m_player, &PlayerModel::pendingChanged, this, &GameView::sendKeys);
    }
    stageFrame();
    sendKeys();
    emit playerChanged();
}

void GameView::stageFrame()
{
    m_frame = m_player ? m_player->frame() : QImage{};
    ++m_revision;
    update();
}

QSGNode *GameView::updatePaintNode(QSGNode *old, UpdatePaintNodeData *)
{
    if (m_frame.isNull()) {
        delete old;
        return nullptr;
    }
    auto *node = static_cast<FrameNode *>(old);
    if (!node)
        node = new FrameNode(window());
    if (!node->image->texture() || node->revision != m_revision) {
        auto *texture = window()->createTextureFromImage(m_frame, QQuickWindow::TextureIsOpaque);
        if (!texture) {
            delete node;
            return nullptr;
        }
        node->image->setTexture(texture);
        node->revision = m_revision;
    }
    // The reference player presents the N64 aperture as 4:3. Scanout row
    // count can be one field high and is no substitute for display geometry.
    const QSizeF fitted = QSizeF(4, 3).scaled(boundingRect().size(), Qt::KeepAspectRatio);
    node->image->setRect(QRectF(QPointF((width() - fitted.width()) / 2,
                                       (height() - fitted.height()) / 2), fitted));
    return node;
}

void GameView::geometryChange(const QRectF &geometry, const QRectF &oldGeometry)
{
    QQuickItem::geometryChange(geometry, oldGeometry);
    if (geometry.size() != oldGeometry.size())
        update();
}

bool GameView::windowFocused() const
{
    // Active window groups can include a transient that receives the keys.
    return window() && QGuiApplication::focusWindow() == window();
}

QString PlayerModel::bindKey(int index, int key)
{
    if (phase() != Paused || pending() != None)
        return tr("Pause the game before changing keys.");
    const auto error = m_keyboard.bind(index, key);
    emit keyLabelsChanged();
    return error;
}

QString PlayerModel::useKeyLayout(KeyLayout layout)
{
    if (phase() != Paused || pending() != None)
        return tr("Pause the game before changing keys.");
    const auto edit = layout == LeftHandKeys ? PinchKeyEdit::LeftHand
        : layout == RightHandKeys ? PinchKeyEdit::RightHand : PinchKeyEdit::Default;
    const auto error = m_keyboard.useLayout(edit);
    emit keyLabelsChanged();
    return error;
}

int PlayerModel::toggleMask(int port) const
{
    return m_player && port >= 0 ? pinch_toggle_mask(m_player.get(), std::size_t(port)) : -1;
}

QString PlayerModel::setToggleMask(int port, int mask)
{
    if (!m_player || port < 0 || port >= 4 || mask < 0 || mask > 0xffff)
        return tr("Choose a valid controller and button.");
    switch (pinch_toggle_change(m_player.get(), borrowed(m_profile.toUtf8()), std::size_t(port), std::uint16_t(mask))) {
    case PinchKeyChange::Saved: return {};
    case PinchKeyChange::Invalid: return tr("Pause the game and choose a valid button.");
    case PinchKeyChange::Unsynced: return tr("Toggle buttons changed, but saving couldn’t be confirmed. Try again.");
    case PinchKeyChange::Failed: return tr("Toggle buttons unchanged. Check the profile folder and any other open windows.");
    }
    return tr("Couldn’t change the toggle buttons.");
}

void GameView::sendKeys()
{
    const bool focused = windowFocused();
    const bool active = m_player && focused && hasActiveFocus()
        && m_player->phase() == PlayerModel::Playing && m_player->pending() == PlayerModel::None;
    if (!active)
        m_heldKeys.clear();
    if (m_player) {
        std::uint32_t mask = 0;
        for (int bit : std::as_const(m_heldKeys))
            mask |= std::uint32_t{1} << bit;
        m_player->keys(mask, active, focused);
    }
}

void GameView::handleKey(QKeyEvent *event, bool pressed)
{
    // A modifier change can change the logical key before release. Track
    // physical presses when available, keeping keypad aliases independent.
    const quint64 id = event->nativeScanCode()
        ? (quint64{1} << 32) | event->nativeScanCode()
        : quint64(event->key()) | (event->modifiers() & Qt::KeypadModifier);
    const int bit = m_player ? m_player->keyBit(event->key()) : -1;
#ifdef Q_OS_LINUX
    const bool stale = pressed && m_xcbFocus->stalePress(*event);
#endif
    if (pressed ? bit < 0 || (event->modifiers() & ~Qt::KeypadModifier) : !m_heldKeys.contains(id)) {
        event->ignore();
        return;
    }
#ifdef Q_OS_LINUX
    if (stale) {
        event->accept();
        return;
    }
#endif
    if (!event->isAutoRepeat()) {
        if (pressed)
            m_heldKeys.insert(id, bit);
        else
            m_heldKeys.remove(id);
        sendKeys();
    }
    event->accept();
}

void GameView::keyPressEvent(QKeyEvent *event) { handleKey(event, true); }
void GameView::keyReleaseEvent(QKeyEvent *event) { handleKey(event, false); }
