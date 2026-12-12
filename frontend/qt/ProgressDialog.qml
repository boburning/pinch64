// SPDX-License-Identifier: GPL-3.0-or-later
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts

Dialog {
    id: progressDialog
    required property PlayerModel player
    readonly property bool busy: player.pending !== PlayerModel.None
    readonly property bool recover: player.stateResult === PlayerModel.RecoverRenderer
    property Item restoreFocusTo: null
    modal: true
    focus: true
    padding: 2 * Theme.space
    title: qsTr("Game progress")

    function actions() {
        return [captureButton, loadButton, closeButton]
    }

    onOpened: closeButton.forceActiveFocus(Qt.TabFocusReason)
    onClosed: restoreFocusTo = null
    Connections {
        target: progressDialog.player
        function onPendingChanged() {
            if (!progressDialog.busy && progressDialog.opened && progressDialog.restoreFocusTo) {
                const target = progressDialog.restoreFocusTo
                progressDialog.restoreFocusTo = null
                Qt.callLater(() => {
                    if (progressDialog.opened)
                        (target.enabled ? target : closeButton).forceActiveFocus(Qt.TabFocusReason)
                })
            }
        }
    }

    background: Rectangle {
        color: Theme.surface
        border.color: Theme.controlLine
        radius: 2 * Theme.corner
    }
    Overlay.modal: Rectangle { color: "#9e100d15" }

    contentItem: ColumnLayout {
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
        PlayerButton {
            id: captureButton
            objectName: "captureStateButton"
            Layout.fillWidth: true
            enabled: !progressDialog.busy && progressDialog.player.phase === PlayerModel.Paused
            text: progressDialog.player.pending === PlayerModel.CapturingState ? qsTr("Saving state…")
                : progressDialog.player.hasState ? qsTr("Replace temporary state") : qsTr("Save temporary state")
            onClicked: {
                progressDialog.restoreFocusTo = captureButton
                progressDialog.player.captureState()
            }
        }
        PlayerButton {
            id: loadButton
            objectName: "loadStateButton"
            Layout.fillWidth: true
            enabled: !progressDialog.busy && (progressDialog.recover
                || (progressDialog.player.hasState && progressDialog.player.phase === PlayerModel.Paused))
            text: progressDialog.player.pending === PlayerModel.LoadingState ? qsTr("Restoring…")
                : progressDialog.recover ? qsTr("Recover current game") : qsTr("Load temporary state")
            onClicked: {
                progressDialog.restoreFocusTo = loadButton
                progressDialog.player.loadState()
            }
        }
        Label {
            objectName: "stateFeedback"
            Layout.fillWidth: true
            visible: text.length > 0
            text: {
                if (progressDialog.busy)
                    return ""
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
                default: return ""
                }
            }
            color: Theme.text
            wrapMode: Text.WordWrap
            onTextChanged: if (visible) Accessible.announce(text, Accessible.Polite)
        }
        PlayerButton {
            id: closeButton
            objectName: "closeProgressButton"
            Layout.alignment: Qt.AlignRight
            text: qsTr("Close")
            onClicked: progressDialog.close()
        }
    }
}
