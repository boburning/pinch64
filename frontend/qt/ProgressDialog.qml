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
    readonly property bool canRestart: !busy && player.phase === PlayerModel.Paused && !player.saveBlocked
    property Item restoreFocusTo: null
    property bool confirmingRestart: false
    property bool restartRefused: false
    modal: true
    focus: true
    padding: 2 * Theme.space
    title: confirmingRestart ? qsTr("Restart game?") : qsTr("Game progress")
    closePolicy: Popup.CloseOnPressOutside

    // The new pane can put Confirm under the opening click. Keep it out
    // of both hit testing and controller navigation for the double-click
    // interval, including commands already queued in this input batch.
    Timer {
        id: restartGuard
        interval: Application.styleHints.mouseDoubleClickInterval
    }

    function actions() {
        return confirmingRestart ? [cancelRestart, confirmRestart]
            : [captureButton, loadButton, restartButton, closeButton]
    }

    function revealFocusedAction() {
        if (!opened || !scroll.viewport)
            return
        const button = actions().find(action => action.activeFocus)
        if (button)
            revealScrollItem(scroll.viewport, button)
    }

    function cancelConfirmation() {
        confirmingRestart = false
        const target = restartButton.enabled ? restartButton : closeButton
        target.forceActiveFocus(Qt.TabFocusReason)
    }

    function goBack() {
        if (confirmingRestart)
            cancelConfirmation()
        else
            close()
    }

    onOpened: {
        scroll.viewport.contentY = 0
        closeButton.forceActiveFocus(Qt.TabFocusReason)
    }
    onClosed: {
        restoreFocusTo = null
        confirmingRestart = false
        restartRefused = false
    }
    onCanRestartChanged: {
        if (confirmingRestart && !canRestart)
            cancelConfirmation()
    }

    Connections {
        target: progressDialog.player
        function onPendingChanged() {
            if (!progressDialog.busy && progressDialog.opened && progressDialog.restoreFocusTo) {
                const target = progressDialog.restoreFocusTo
                progressDialog.restoreFocusTo = null
                Qt.callLater(() => {
                    if (progressDialog.opened && !progressDialog.confirmingRestart)
                        (target.enabled ? target : closeButton).forceActiveFocus(Qt.TabFocusReason)
                })
            }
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
                visible: !progressDialog.confirmingRestart
                enabled: visible
                spacing: Theme.space
                Label {
                    Layout.fillWidth: true
                    visible: progressDialog.player.installedPaks.includes(PlayerModel.ControllerPak)
                    text: qsTr("Each controller’s memory card is shared across games in this profile. Initialize new cards from the game if asked.")
                    color: Theme.secondary
                    wrapMode: Text.WordWrap
                }
                Label {
                    Layout.fillWidth: true
                    text: progressDialog.player.cartridgeSave ? qsTr("Use the game’s own save to keep progress after ending the session.")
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
                    enabled: !progressDialog.busy && progressDialog.player.phase === PlayerModel.Paused
                    text: progressDialog.player.pending === PlayerModel.CapturingState ? qsTr("Saving state…")
                        : progressDialog.player.hasState ? qsTr("Replace temporary state") : qsTr("Save temporary state")
                    onClicked: {
                        progressDialog.restartRefused = false
                        progressDialog.restoreFocusTo = captureButton
                        progressDialog.player.captureState()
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
                    }
                }
                ProgressButton {
                    id: restartButton
                    objectName: "restartGameButton"
                    Layout.fillWidth: true
                    enabled: progressDialog.canRestart
                    text: qsTr("Restart game…")
                    onClicked: {
                        progressDialog.restartRefused = false
                        restartGuard.restart()
                        progressDialog.confirmingRestart = true
                        cancelRestart.forceActiveFocus(Qt.TabFocusReason)
                    }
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
                            : qsTr("Game progress hasn’t been saved yet. Make the profile folder writable and resume to retry.")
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
                visible: progressDialog.confirmingRestart
                enabled: visible
                spacing: Theme.space
                Label {
                    id: restartWarning
                    Layout.fillWidth: true
                    text: qsTr("Unsaved progress will be lost. Cartridge and Controller Pak saves will be kept.")
                    color: Theme.text
                    wrapMode: Text.WordWrap
                    Accessible.role: Accessible.Paragraph
                }
                ProgressButton {
                    id: cancelRestart
                    objectName: "cancelRestartButton"
                    Layout.fillWidth: true
                    text: qsTr("Cancel")
                    Accessible.description: restartWarning.text
                    onClicked: progressDialog.cancelConfirmation()
                }
                ProgressButton {
                    id: confirmRestart
                    objectName: "confirmRestartButton"
                    Layout.fillWidth: true
                    enabled: progressDialog.canRestart && !restartGuard.running
                    text: qsTr("Restart game")
                    Accessible.description: restartWarning.text
                    onClicked: {
                        progressDialog.confirmingRestart = false
                        closeButton.forceActiveFocus(Qt.TabFocusReason)
                        if (!progressDialog.player.restartGame()) {
                            progressDialog.restartRefused = true
                            progressDialog.cancelConfirmation()
                        }
                    }
                }
            }
        }
    }
}
