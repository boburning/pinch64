// SPDX-License-Identifier: GPL-3.0-or-later
pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts

Dialog {
    id: progressDialog
    required property PlayerModel player
    required property var revealScrollItem
    readonly property bool busy: player.pending !== PlayerModel.None
    readonly property bool recover: player.stateResult === PlayerModel.RecoverRenderer
    readonly property bool canRestart: canCapture && !player.saveBlocked
    readonly property bool hasGameCard: player.cards.includes(PlayerModel.GameCard)
    property Item restoreFocusTo: null
    property Item confirmationSource: null
    readonly property bool replacing: confirmationSource === captureButton
    property bool ending: false
    property bool copyBeforeEnd: false
    signal endConfirmed(bool copy)
    readonly property bool confirming: ending || confirmationSource !== null
    readonly property bool canConfirm: ending ? !busy && player.saveProgramming
        : replacing ? canCapture && player.hasState
        : confirmationSource === restartButton && canRestart
    readonly property bool canCapture: !busy && player.phase === PlayerModel.Paused
    property bool restartRefused: false
    modal: true
    focus: true
    padding: 2 * Theme.space
    title: ending ? qsTr("End during a save?")
        : replacing ? qsTr("Replace temporary state?")
        : confirming ? qsTr("Restart game?") : qsTr("Game progress")
    closePolicy: Popup.CloseOnPressOutside

    // The new pane can put Confirm under the opening click. Keep it out
    // of both hit testing and controller navigation for the double-click
    // interval, including commands already queued in this input batch.
    ConfirmationTimer {
        id: confirmationGuard
        interval: Application.styleHints.mouseDoubleClickInterval
        singleShot: true
        timerType: Qt.PreciseTimer
    }

    function actions() {
        return confirming ? [cancelProgress, confirmProgress]
            : [captureButton, loadButton, restartButton, closeButton]
    }

    function revealFocusedAction() {
        if (!opened || !scroll.viewport)
            return
        const button = actions().find(action => action.activeFocus)
        if (button)
            revealScrollItem(scroll.viewport, button)
    }

    function askToConfirm(source: Item) {
        restartRefused = false
        // A load or capture may have finished in this same input batch.
        // Its queued focus restoration no longer owns the next action.
        restoreFocusTo = null
        confirmationGuard.start()
        confirmationSource = source
        cancelProgress.forceActiveFocus(Qt.TabFocusReason)
    }

    function confirmEnd(copy: bool) {
        copyBeforeEnd = copy
        confirmationGuard.start()
        ending = true
        open()
    }

    function saveState() {
        restartRefused = false
        restoreFocusTo = captureButton
        player.captureState()
        // The first poll can already see completion, with no pendingChanged.
        restoreActionFocus()
    }

    function cancelConfirmation() {
        if (ending) {
            close()
            return
        }
        const source = confirmationSource
        confirmationSource = null
        confirmationGuard.stop()
        const target = source && source.enabled ? source : closeButton
        target.forceActiveFocus(Qt.TabFocusReason)
    }

    function goBack() {
        if (confirming)
            cancelConfirmation()
        else
            close()
    }

    onOpened: {
        scroll.viewport.contentY = 0
        const target = ending ? cancelProgress : closeButton
        target.forceActiveFocus(Qt.TabFocusReason)
    }
    onClosed: {
        ending = false
        restoreFocusTo = null
        confirmationSource = null
        confirmationGuard.stop()
        restartRefused = false
    }
    onCanConfirmChanged: {
        if (confirming && !canConfirm)
            cancelConfirmation()
    }

    function restoreActionFocus() {
        if (!opened || busy || confirming || !restoreFocusTo)
            return
        const target = restoreFocusTo.enabled ? restoreFocusTo : closeButton
        restoreFocusTo = null
        target.forceActiveFocus(Qt.TabFocusReason)
    }

    Connections {
        target: progressDialog.player
        function onPendingChanged() {
            if (!progressDialog.busy && progressDialog.restoreFocusTo)
                Qt.callLater(progressDialog.restoreActionFocus)
        }
    }

    component ProgressButton: PlayerButton {
        onActiveFocusChanged: if (activeFocus) Qt.callLater(progressDialog.revealFocusedAction)
        Keys.onPressed: event => {
            if ((event.key === Qt.Key_Return || event.key === Qt.Key_Enter)
                && !(event.modifiers & ~Qt.KeypadModifier)) {
                event.accepted = true
                if (!event.isAutoRepeat)
                    click()
            }
        }
    }

    background: Rectangle {
        color: Theme.surface
        border.color: Theme.controlLine
        radius: 2 * Theme.corner
    }
    Overlay.modal: Rectangle { color: "#9e100d15" }

    contentItem: ScrollView {
        id: scroll
        readonly property Flickable viewport: contentItem as Flickable
        clip: true
        implicitHeight: contentHeight
        contentWidth: availableWidth
        contentHeight: layout.implicitHeight + 2 * layout.y
        ScrollBar.horizontal.policy: ScrollBar.AlwaysOff
        onAvailableHeightChanged: Qt.callLater(progressDialog.revealFocusedAction)
        onContentHeightChanged: Qt.callLater(progressDialog.revealFocusedAction)
        Keys.onEscapePressed: event => {
            event.accepted = event.modifiers === Qt.NoModifier
            if (event.accepted && !event.isAutoRepeat)
                progressDialog.goBack()
        }

        ColumnLayout {
            id: layout
            x: 4
            y: x
            width: scroll.contentWidth - 2 * x
            spacing: Theme.space

            ColumnLayout {
                Layout.fillWidth: true
                visible: !progressDialog.confirming
                enabled: visible
                spacing: Theme.space
                Label {
                    Layout.fillWidth: true
                    visible: progressDialog.player.installedPaks.includes(PlayerModel.ControllerPak)
                    text: progressDialog.hasGameCard
                        ? qsTr("This game’s card is kept separately. Use Paks to select a numbered card if your earlier saves are on it.")
                        : qsTr("Numbered cards are shared across games in this profile. Initialize new cards from the game if asked.")
                    color: Theme.secondary
                    wrapMode: Text.WordWrap
                }
                Label {
                    Layout.fillWidth: true
                    text: progressDialog.player.cartridgeSave || progressDialog.hasGameCard
                        ? qsTr("Use the game’s own save to keep progress after ending the session.")
                        : qsTr("This cartridge doesn’t have an ordinary save.")
                    color: Theme.secondary
                    wrapMode: Text.WordWrap
                }
                Label {
                    Layout.fillWidth: true
                    text: qsTr("A temporary state keeps one point in this session. It clears when you end the game.")
                    color: Theme.secondary
                    wrapMode: Text.WordWrap
                }
                ProgressButton {
                    id: captureButton
                    objectName: "captureStateButton"
                    Layout.fillWidth: true
                    enabled: progressDialog.canCapture
                    text: progressDialog.player.pending === PlayerModel.CapturingState ? qsTr("Saving state…")
                        : progressDialog.player.hasState ? qsTr("Replace temporary state…") : qsTr("Save temporary state")
                    onClicked: {
                        if (progressDialog.player.hasState)
                            progressDialog.askToConfirm(captureButton)
                        else
                            progressDialog.saveState()
                    }
                }
                ProgressButton {
                    id: loadButton
                    objectName: "loadStateButton"
                    Layout.fillWidth: true
                    enabled: !progressDialog.busy && (progressDialog.recover
                        || (progressDialog.player.hasState && progressDialog.player.phase === PlayerModel.Paused))
                    text: progressDialog.player.pending === PlayerModel.LoadingState ? qsTr("Restoring…")
                        : progressDialog.recover ? qsTr("Recover current game") : qsTr("Load temporary state")
                    onClicked: {
                        progressDialog.restartRefused = false
                        progressDialog.restoreFocusTo = loadButton
                        progressDialog.player.loadState()
                        progressDialog.restoreActionFocus()
                    }
                }
                ProgressButton {
                    id: restartButton
                    objectName: "restartGameButton"
                    Layout.fillWidth: true
                    enabled: progressDialog.canRestart
                    text: qsTr("Restart game…")
                    onClicked: progressDialog.askToConfirm(restartButton)
                }
                Label {
                    objectName: "stateFeedback"
                    Layout.fillWidth: true
                    visible: text.length > 0
                    text: {
                        if (progressDialog.player.pending === PlayerModel.Restarting)
                            return qsTr("Restarting game…")
                        if (progressDialog.busy)
                            return ""
                        if (progressDialog.restartRefused)
                            return progressDialog.player.problem || qsTr("The game couldn’t restart. Try again.")
                        switch (progressDialog.player.stateResult) {
                        case PlayerModel.Captured: return qsTr("Temporary state saved.")
                        case PlayerModel.Loaded: return qsTr("State loaded. Resume from the pause menu.")
                        case PlayerModel.CaptureUnavailable: return qsTr("A state couldn’t be saved here. Resume and try again.")
                        case PlayerModel.SavePending: return progressDialog.player.saveConflict
                            ? qsTr("Close Game progress to see which files changed outside Pinch64.")
                            : qsTr("Close Game progress for save recovery steps in the pause menu.")
                        case PlayerModel.ProtectProgress: return qsTr("Loading would replace your cartridge progress. Save a new temporary state to keep your current progress.")
                        case PlayerModel.DifferentPaks: return qsTr("Use the same cards and Paks on the same controllers as when you saved this state.")
                        case PlayerModel.ProtectControllerPak: return qsTr("Loading would replace Controller Pak progress. Save a new temporary state to keep your current progress.")
                        case PlayerModel.LoadFailed: return qsTr("The state couldn’t load. Your current game and progress were kept.")
                        case PlayerModel.RecoverRenderer: return qsTr("Graphics stopped during loading. Recover the current game to keep playing.")
                        case PlayerModel.Recovered: return qsTr("The current game recovered. You can resume or try loading again.")
                        case PlayerModel.Restarted: return qsTr("Game restarted. Resume from the pause menu.")
                        case PlayerModel.RestartFailed: return progressDialog.player.problem
                        default: return ""
                        }
                    }
                    color: Theme.text
                    wrapMode: Text.WordWrap
                    onTextChanged: if (progressDialog.opened && text.length > 0) Accessible.announce(text, Accessible.Polite)
                }
                ProgressButton {
                    id: closeButton
                    objectName: "closeProgressButton"
                    Layout.alignment: Qt.AlignRight
                    text: qsTr("Close")
                    onClicked: progressDialog.close()
                }
            }

            ColumnLayout {
                Layout.fillWidth: true
                visible: progressDialog.confirming
                enabled: visible
                spacing: Theme.space
                Label {
                    id: progressWarning
                    Layout.fillWidth: true
                    objectName: "progressWarning"
                    text: progressDialog.ending
                        ? progressDialog.copyBeforeEnd
                            ? qsTr("The cartridge is still saving. The copy will contain only completed writes. Ending will lose the unfinished write.")
                            : qsTr("The cartridge is still saving. Ending now will lose the unfinished write. Previously completed saves will be kept.")
                        : progressDialog.replacing
                        ? qsTr("You’ll lose the previous temporary state. You can’t undo this.")
                        : progressDialog.player.saveProgramming
                            ? qsTr("The cartridge is still saving. Restarting now will lose the unfinished write and unsaved play. Cancel and resume to let saving finish.")
                        : qsTr("Unsaved progress will be lost. Cartridge and Controller Pak saves will be kept.")
                    color: Theme.text
                    wrapMode: Text.WordWrap
                    Accessible.role: Accessible.Paragraph
                }
                ProgressButton {
                    id: cancelProgress
                    objectName: "cancelProgressButton"
                    Layout.fillWidth: true
                    text: qsTr("Cancel")
                    Accessible.description: progressWarning.text
                    onClicked: progressDialog.cancelConfirmation()
                }
                ProgressButton {
                    id: confirmProgress
                    objectName: "confirmProgressButton"
                    Layout.fillWidth: true
                    enabled: progressDialog.canConfirm && !confirmationGuard.active
                    text: progressDialog.ending
                        ? (progressDialog.copyBeforeEnd ? qsTr("Choose copy folder…") : qsTr("End session"))
                        : progressDialog.replacing ? qsTr("Replace state") : qsTr("Restart game")
                    Accessible.description: progressWarning.text
                    onClicked: {
                        if (progressDialog.ending) {
                            progressDialog.close()
                            progressDialog.endConfirmed(progressDialog.copyBeforeEnd)
                            return
                        }
                        const replace = progressDialog.replacing
                        progressDialog.confirmationSource = null
                        closeButton.forceActiveFocus(Qt.TabFocusReason)
                        if (replace) {
                            progressDialog.saveState()
                        } else if (!progressDialog.player.restartGame()) {
                            progressDialog.restartRefused = true
                            const target = restartButton.enabled ? restartButton : closeButton
                            target.forceActiveFocus(Qt.TabFocusReason)
                        }
                    }
                }
            }
        }
    }
}
