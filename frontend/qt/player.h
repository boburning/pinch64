// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include "bridge.h"
#include "keyboard.h"

#include <QHash>
#include <QImage>
#include <QObject>
#include <QPointer>
#include <QQuickItem>
#include <QQuickWindow>
#include <QStringList>
#include <QVariantList>
#include <QTimer>
#include <QTranslator>
#include <QUrl>
#include <QtQml/qqmlregistration.h>
#include <atomic>
#include <memory>

// Call before constructing the Qt application.
void configurePlayerWindowUpdates();
// Install the English plural forms on the application. Translations
// installed later take priority.
bool installPluralForms(QTranslator &translator);

class PlayerModel final : public QObject {
    Q_OBJECT
    QML_ELEMENT
    QML_UNCREATABLE("The application owns its player")
    Q_PROPERTY(QStringList keyLabels READ keyLabels NOTIFY keyLabelsChanged)
    Q_PROPERTY(QString setupWarning READ setupWarning CONSTANT)
    Q_PROPERTY(QString padWarning READ padWarning CONSTANT)
    Q_PROPERTY(QString toggleWarning READ toggleWarning CONSTANT)
    Q_PROPERTY(QString keyboardWarning READ keyboardWarning CONSTANT)
    Q_PROPERTY(Phase phase READ phase NOTIFY phaseChanged)
    Q_PROPERTY(Pending pending READ pending NOTIFY pendingChanged)
    Q_PROPERTY(QString problem READ problem NOTIFY statusChanged)
    Q_PROPERTY(QString gameName READ gameName NOTIFY statusChanged)
    Q_PROPERTY(QStringList archiveGames READ archiveGames NOTIFY pendingChanged)
    Q_PROPERTY(bool returnFailed READ returnFailed NOTIFY statusChanged)
    Q_PROPERTY(bool saveConflict READ saveConflict NOTIFY statusChanged)
    Q_PROPERTY(bool bufferedEeprom READ bufferedEeprom NOTIFY statusChanged)
    Q_PROPERTY(bool eepromWriteRejected READ eepromWriteRejected NOTIFY statusChanged)
    Q_PROPERTY(bool saveProgramming READ saveProgramming NOTIFY statusChanged)
    Q_PROPERTY(bool saveBlocked READ saveBlocked NOTIFY statusChanged)
    Q_PROPERTY(bool controllerPauseAvailable READ controllerPauseAvailable NOTIFY statusChanged)
    Q_PROPERTY(bool pauseOnDisconnect READ pauseOnDisconnect WRITE setPauseOnDisconnect NOTIFY statusChanged)
    Q_PROPERTY(int requestedMemoryMiB READ requestedMemoryMiB WRITE setRequestedMemoryMiB NOTIFY statusChanged)
    Q_PROPERTY(bool expansionConflict READ expansionConflict NOTIFY statusChanged)
    Q_PROPERTY(bool expansionActive READ expansionActive NOTIFY statusChanged)
    Q_PROPERTY(QString saveBoard READ saveBoard NOTIFY statusChanged)
    Q_PROPERTY(bool cartridgeSave READ cartridgeSave NOTIFY statusChanged)
    Q_PROPERTY(QList<int> gamePorts READ gamePorts NOTIFY statusChanged)
    Q_PROPERTY(int missingSaveCard READ missingSaveCard NOTIFY statusChanged)
    Q_PROPERTY(bool cardNoteRisk READ cardNoteRisk NOTIFY statusChanged)
    Q_PROPERTY(int cardRiskPort READ cardRiskPort NOTIFY statusChanged)
    Q_PROPERTY(bool gameCardAvailable READ gameCardAvailable NOTIFY statusChanged)
    Q_PROPERTY(QList<int> autoPaks READ autoPaks NOTIFY statusChanged)
    Q_PROPERTY(QString nextCardConflict READ nextCardConflict NOTIFY statusChanged)
    Q_PROPERTY(QList<int> gamePaks READ gamePaks NOTIFY statusChanged)
    Q_PROPERTY(quint32 sessionPaks READ sessionPaks NOTIFY statusChanged)
    Q_PROPERTY(quint32 sessionPorts READ sessionPorts NOTIFY statusChanged)
    Q_PROPERTY(QList<int> presence READ presence NOTIFY statusChanged)
    Q_PROPERTY(QList<int> requestedPaks READ requestedPaks NOTIFY statusChanged)
    Q_PROPERTY(QList<int> cards READ cards NOTIFY statusChanged)
    Q_PROPERTY(QVariantList cardNotes READ cardNotes NOTIFY statusChanged)
    Q_PROPERTY(QStringList cardSpace READ cardSpace NOTIFY statusChanged)
    Q_PROPERTY(QList<int> installedPaks READ installedPaks NOTIFY statusChanged)
    Q_PROPERTY(QStringList gamepadNames READ gamepadNames NOTIFY gamepadsChanged)
    Q_PROPERTY(quint32 gamepadRevision READ gamepadRevision NOTIFY gamepadsChanged)
    Q_PROPERTY(quint32 missingGamepads READ missingGamepads NOTIFY gamepadsChanged)
    Q_PROPERTY(int reconnectPort READ reconnectPort NOTIFY reconnectPortChanged)
    Q_PROPERTY(quint32 movingGamepadSticks READ movingGamepadSticks NOTIFY gamepadActivityChanged)
    Q_PROPERTY(bool hasState READ hasState NOTIFY statusChanged)
    Q_PROPERTY(bool recoveryFailed READ recoveryFailed NOTIFY statusChanged)
    Q_PROPERTY(bool selectingSave READ selectingSave NOTIFY statusChanged)
    Q_PROPERTY(bool recoveringCard READ recoveringCard NOTIFY statusChanged)
    Q_PROPERTY(QUrl profileCardFolder READ profileCardFolder CONSTANT)
    Q_PROPERTY(bool restoringIncomplete READ restoringIncomplete NOTIFY statusChanged)
    Q_PROPERTY(bool restoringMissingCard READ restoringMissingCard NOTIFY statusChanged)
    Q_PROPERTY(QString recoveryCardName READ recoveryCardName NOTIFY statusChanged)
    Q_PROPERTY(QString recoverySourcePath READ recoverySourcePath NOTIFY statusChanged)
    Q_PROPERTY(bool recoveringForeignSave READ recoveringForeignSave NOTIFY statusChanged)
    Q_PROPERTY(QString recoveryDestinationPath READ recoveryDestinationPath NOTIFY statusChanged)
    Q_PROPERTY(QString recoveryFeedback READ recoveryFeedback NOTIFY statusChanged)
    Q_PROPERTY(QString copyFeedback READ copyFeedback NOTIFY statusChanged)
    Q_PROPERTY(bool pakBusy READ pakBusy NOTIFY statusChanged)
    Q_PROPERTY(QString pakFeedback READ pakFeedback NOTIFY statusChanged)
    Q_PROPERTY(StateResult stateResult READ stateResult NOTIFY statusChanged)
    Q_PROPERTY(bool audioUnavailable READ audioUnavailable NOTIFY statusChanged)
    Q_PROPERTY(bool speedLimited READ speedLimited NOTIFY statusChanged)
    Q_PROPERTY(qulonglong fields READ fields NOTIFY progressChanged)
    Q_PROPERTY(qulonglong guestTicks READ guestTicks NOTIFY progressChanged)
    Q_PROPERTY(Picture picture READ picture NOTIFY progressChanged)
    Q_PROPERTY(QUrl lightWordmark READ lightWordmark CONSTANT)
    Q_PROPERTY(QUrl darkWordmark READ darkWordmark CONSTANT)
    Q_PROPERTY(QUrl mascot READ mascot CONSTANT)

public:
    enum Presence { Auto, Connected, Empty };
    Q_ENUM(Presence)
    enum PakChoice { NoPak, ControllerPak, RumblePak, AutoPak = 4 };
    Q_ENUM(PakChoice)
    enum Card { GameCard = 5 };
    Q_ENUM(Card)
    enum Phase { Home, Playing, Paused, Interrupted };
    Q_ENUM(Phase)
    enum Pending { None, Opening, Pausing, Resuming, Returning, CapturingState, LoadingState, Choosing,
                   ChangingPak, CopyingSaves, Recovering, Restarting, ConfirmingRecovery };
    Q_ENUM(Pending)
    enum MenuCommand { NoMenuCommand, TogglePause, PreviousControl, NextControl, ActivateControl, ScrollUp, ScrollDown };
    Q_ENUM(MenuCommand)
    enum ReportSave { ReportSaved, ReportNeedsJson, ReportAlreadyExists, ReportWriteError };
    Q_ENUM(ReportSave)
    enum StateResult { Idle, Captured, Loaded, CaptureUnavailable, SavePending, ProtectProgress, LoadFailed,
                       RecoverRenderer, Recovered, ProtectControllerPak, DifferentPaks, Restarted, RestartFailed };
    Q_ENUM(StateResult)
    // Whether the current run has started a VI field (crates/pinch64-qt/src/player.rs).
    enum Picture { PictureShown, PictureStarting, PictureMissing };
    Q_ENUM(Picture)
    enum KeyLayout { StandardKeys, LeftHandKeys, RightHandKeys };
    Q_ENUM(KeyLayout)

    PlayerModel(QString profile, QString brand);
    ~PlayerModel() override;
    int keyBit(int key) const { return m_keyboard.bit(key); }
    QStringList keyLabels() const { return m_keyboard.labels(); }
    QString setupWarning() const { return m_setupWarning; }
    Q_INVOKABLE QString saveSetup();
    Q_INVOKABLE QString createCard();
    Q_INVOKABLE QString importCard(const QUrl &source);
    Q_INVOKABLE void resetSetup();
    Q_INVOKABLE bool clearControllerOverrides();
    QString padWarning() const { return m_padWarning; }
    QString toggleWarning() const { return m_toggleWarning; }
    Q_INVOKABLE int stickValue(int port, bool full) const;
    Q_INVOKABLE QString changeStick(int port, int dead, int full);
    Q_INVOKABLE int padSource(int port, int action) const;
    Q_INVOKABLE QString bindPad(int port, int action, int source);
    Q_INVOKABLE QString resetPad(int port);
    QString keyboardWarning() const { return m_keyboard.warning(); }
    Q_INVOKABLE QString bindKey(int index, int key);
    Q_INVOKABLE QString resetKeys() { return useKeyLayout(StandardKeys); }
    Q_INVOKABLE QString useKeyLayout(KeyLayout layout);
    // N64 button bits that toggle on a controller port, as player.rs stores them.
    Q_INVOKABLE int toggleMask(int port) const;
    Q_INVOKABLE QString setToggleMask(int port, int mask);
    bool ready() const { return bool(m_player); }
    Phase phase() const { return static_cast<Phase>(m_view.phase); }
    Pending pending() const { return static_cast<Pending>(m_view.pending); }
    QString problem() const;
    QString gameName() const { return m_gameName; }
    QStringList archiveGames() const { return m_archiveGames; }
    bool returnFailed() const;
    // Cartridge or Controller Pak files changed outside Pinch64. A clock
    // file conflict alone (ClockBit) never blocks and is reported apart.
    bool saveConflict() const { return (m_view.conflicts & ~ClockBit) != 0; }
    bool bufferedEeprom() const { return m_view.bufferedEeprom; }
    bool eepromWriteRejected() const { return m_view.eepromWritesBusy != 0; }
    bool saveProgramming() const { return m_view.saveProgramming; }
    bool saveBlocked() const { return m_view.saveBlocked; }
    bool controllerPauseAvailable() const { return m_view.controllerPauseAvailable; }
    int requestedMemoryMiB() const { return m_view.requestedMemoryMiB; }
    bool expansionConflict() const { return m_view.expansionConflict; }
    bool expansionActive() const { return m_view.expansionActive; }
    bool cartridgeSave() const { return phase() != Home && m_view.saveDevice != PinchSaveDevice::Absent; }
    QString saveBoard() const;
    QList<int> gamePorts() const;
    QString nextCardConflict() const;
    QList<int> gamePaks() const;
    int missingSaveCard() const { return int(m_view.missingSaveCard); }
    bool cardNoteRisk() const { return m_view.cardNoteRisk; }
    int cardRiskPort() const { return int(m_view.cardRiskPort); }
    bool gameCardAvailable() const { return m_view.gameCardAvailable != 0; }
    QList<int> autoPaks() const;
    quint32 sessionPaks() const { return m_view.sessionPaks; }
    quint32 sessionPorts() const { return m_view.sessionPorts; }
    Q_INVOKABLE QString saveGamePort(int port, int mode, bool pak = false);
    QList<int> presence() const;
    Q_INVOKABLE void setPresence(int port, Presence mode);
    QList<int> requestedPaks() const;
    QList<int> cards() const;
    QVariantList cardNotes() const;
    QStringList cardSpace() const;
    QList<int> installedPaks() const;
    bool recoveryFailed() const
    {
        return m_view.recovery != NoRecovery && !selectingSave() && m_view.recovery != Imported;
    }
    bool restoringMissingCard() const { return m_view.recovery == MissingCardRecovery; }
    bool restoringIncomplete() const { return m_view.recovery == IncompleteRecovery; }
    bool selectingSave() const { return m_view.recovery == Selecting || restoringMissingCard() || restoringIncomplete(); }
    bool recoveringCard() const { return m_cardRecovery; }
    QUrl profileCardFolder() const;
    QString recoveryCardName() const;
    QString recoverySourcePath() const { return m_recoverySourcePath; }
    // Kept with the result after the source path clears.
    bool recoveringForeignSave() const { return m_foreignRecovery; }
    QString recoveryDestinationPath() const;
    QString recoveryFeedback() const;
    QString copyFeedback() const;
    Q_INVOKABLE bool copySaves(const QUrl &folder, bool endAfterCopy);
    // Target: 1 Mupen64Plus, 2 Project64, 3 RetroArch.
    Q_INVOKABLE bool exportSaves(const QUrl &folder, int target);
    bool pakBusy() const;
    QString pakFeedback() const;
    Q_INVOKABLE void changePak(int port, PakChoice choice, int card);
    Q_INVOKABLE void setRequestedPak(int port, PakChoice requested);
    QStringList gamepadNames() const;
    quint32 gamepadRevision() const { return m_view.gamepadRevision; }
    quint32 missingGamepads() const { return m_view.missingGamepads; }
    int reconnectPort() const { return int(m_view.reconnectPort) - 1; }
    quint32 movingGamepadSticks() const { return m_view.movingGamepadSticks; }
    bool hasState() const { return m_view.hasState; }
    StateResult stateResult() const { return static_cast<StateResult>(m_view.stateResult); }
    bool pauseOnDisconnect() const { return m_view.pauseOnDisconnect; }
    void setPauseOnDisconnect(bool enabled);
    void setRequestedMemoryMiB(int requested);
    bool audioUnavailable() const { return m_view.audioUnavailable; }
    // Sustained worker pressure. Native rendering is fixed, so no other
    // picture setting is offered.
    bool speedLimited() const { return m_view.sustainedOverBudget; }
    qulonglong fields() const { return m_view.fields; }
    qulonglong guestTicks() const { return m_view.guestTicks; }
    Picture picture() const { return static_cast<Picture>(m_view.picture); }
    const QImage &frame() const { return m_frame; }
    QUrl lightWordmark() const;
    QUrl darkWordmark() const;
    QUrl mascot() const;

    Q_INVOKABLE void openGame(const QUrl &file);
    Q_INVOKABLE void openBuffered(const QUrl &file);
    Q_INVOKABLE void openPaused(const QUrl &file);
    Q_INVOKABLE bool recoverSave(const QUrl &game, const QUrl &source);
    Q_INVOKABLE bool recoverCard(const QUrl &source);
    Q_INVOKABLE void selectGame(int row);
    Q_INVOKABLE void confirmRecovery();
    Q_INVOKABLE void cancelOpen();
    Q_INVOKABLE void pause();
    Q_INVOKABLE void resume();
    Q_INVOKABLE void resumeForPaks();
    Q_INVOKABLE void endSession();
    Q_INVOKABLE void endDuringSave();
    Q_INVOKABLE void captureState();
    Q_INVOKABLE void loadState();
    Q_INVOKABLE bool restartGame();
    Q_INVOKABLE QString diagnosticReport(QQuickWindow *window) const;
    Q_INVOKABLE ReportSave saveDiagnostic(const QUrl &file, const QString &report) const;
    Q_INVOKABLE QString centerStick(int port, quint32 revision, bool reset);
    Q_INVOKABLE QString beginStickTravel(int port, quint32 revision);
    Q_INVOKABLE QString applyStickTravel(int port, quint32 revision);
    Q_INVOKABLE QString clearStickTravel(int port, quint32 revision);
    Q_INVOKABLE void cancelStickTravel();
    Q_INVOKABLE bool hasStickTravel(int port) const;
    Q_INVOKABLE bool hasLeftStick(int port) const;
    Q_INVOKABLE bool hasStickCenter(int port) const;
    Q_INVOKABLE bool swapGamepads(int first, int second, quint32 revision, bool replace = false);
    Q_INVOKABLE bool reconnectGamepad(int port, quint32 revision);
    void keys(std::uint32_t keys, bool active, bool windowFocused);

signals:
    void keyLabelsChanged();
    void quitRequested();
    void openRequested();
    void phaseChanged();
    void pendingChanged();
    void statusChanged();
    void gamepadsChanged();
    void reconnectPortChanged();
    void gamepadActivityChanged();
    void progressChanged();
    void frameChanged();
    void controllerCommand(PlayerModel::MenuCommand command);

private:
    QString savePath() const;
    QString cardRecoveryFileName() const;
    QString cardRecoveryFeedback() const;
    QString clockPath() const;
    QString gameCardPath(const QString &extension) const;
    bool clockOnly() const;
    QString clockNote() const;
    QString clockConflict() const;
    static constexpr std::uint32_t ClockBit = 1u << 5;
    static constexpr std::uint32_t GameCardBit = 1u << 6;
    static constexpr std::uint32_t GameCardOwnerBit = 1u << 7;
    QString sessionProblem() const;
    enum Recovery { NoRecovery, Selecting, Imported, InvalidCopy, Occupied, Storage, Unconfirmed, InUse, Changed, MissingCardRecovery, IncompleteRecovery };
    bool requestGame(const QUrl &game, const QByteArray &source, bool startPaused, bool buffered = false);
    void poll(bool serviceIo);
    static void scheduleFrame(void *context) noexcept;
    void request(bool accepted);
    QUrl asset(const QString &relative) const;

    std::atomic_bool m_frameQueued{false};
    std::unique_ptr<PinchPlayer, decltype(&pinch_player_destroy)> m_player;
    QString changePad(int port, bool reset, int action, int source);
    QString m_setupWarning;
    QString m_padWarning;
    QString m_toggleWarning;
    Keyboard m_keyboard;
    QString m_profile;
    QString m_brand;
    QString m_gameName;
    QString m_recoverySourcePath;
    QString m_restoredCardName;
    bool m_cardRecovery = false;
    bool m_foreignRecovery = false;
    QStringList m_archiveGames;
    QTimer m_poll;
    QImage m_frame;
    PinchView m_view{};
    std::uint64_t m_requestGeneration = 0;
    bool m_frameChanged = false;
};

class CartridgeDrop : public QQuickItem {
    Q_OBJECT
    QML_ELEMENT
    Q_PROPERTY(PlayerModel *player MEMBER m_player)
    Q_PROPERTY(bool containsDrag READ containsDrag NOTIFY containsDragChanged)

public:
    explicit CartridgeDrop(QQuickItem *parent = nullptr);
    bool containsDrag() const { return m_containsDrag; }

signals:
    void containsDragChanged();

protected:
    bool eventFilter(QObject *watched, QEvent *event) override;

private:
    void setContainsDrag(bool containsDrag);
    QPointer<QQuickWindow> m_window;
    QPointer<PlayerModel> m_player;
    bool m_containsDrag = false;
};

class GameView : public QQuickItem {
    Q_OBJECT
    QML_ELEMENT
    Q_PROPERTY(PlayerModel *player READ player WRITE setPlayer NOTIFY playerChanged)
    Q_PROPERTY(bool windowFocused READ windowFocused NOTIFY windowFocusChanged)

public:
    explicit GameView(QQuickItem *parent = nullptr);
    PlayerModel *player() const { return m_player; }
    void setPlayer(PlayerModel *player);
    bool windowFocused() const;
    Q_INVOKABLE void guardMenuEnter(QQuickItem *button);

signals:
    void playerChanged();
    void windowFocusChanged();
    void cancelMenuEnter();
    void finishMenuEnter(int key);

protected:
    QSGNode *updatePaintNode(QSGNode *old, UpdatePaintNodeData *) override;
    void geometryChange(const QRectF &geometry, const QRectF &oldGeometry) override;
    void keyPressEvent(QKeyEvent *event) override;
    void keyReleaseEvent(QKeyEvent *event) override;

private:
#ifdef Q_OS_LINUX
    class XcbFocusFilter;
    XcbFocusFilter *m_xcbFocus;
#endif
    void stageFrame();
    void sendKeys();
    void handleKey(QKeyEvent *event, bool pressed);
    PlayerModel *m_player = nullptr;
    QImage m_frame;
    QHash<quint64, int> m_heldKeys;
    quint64 m_revision = 0;
};
