// SPDX-License-Identifier: GPL-3.0-or-later
pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts

Dialog {
    id: editor
    required property PlayerModel player
    property int capturing: -1
    property string feedback: ""
    // Logical bits in the shared keyboard mapper, independent of the physical keys.
    readonly property var names: [qsTr("Stick left"), qsTr("Stick right"), qsTr("Stick down"), qsTr("Stick up"),
        qsTr("D-pad up"), qsTr("D-pad down"), qsTr("D-pad left"), qsTr("D-pad right"),
        qsTr("A"), qsTr("B"), qsTr("L"), qsTr("R"), qsTr("Z"),
        qsTr("C up"), qsTr("C down"), qsTr("C left"), qsTr("C right"), qsTr("Start")]
    modal: true
    focus: true
    padding: 2 * Theme.space
    title: qsTr("Keyboard · Controller 1")
    closePolicy: capturing < 0 ? Popup.CloseOnEscape : Popup.NoAutoClose
    onOpened: {
        feedback = player.keyboardWarning
        done.forceActiveFocus(Qt.TabFocusReason)
    }
    onClosed: capturing = -1

    function actions() {
        const buttons = [leftHand, rightHand]
        for (let i = 0; i < bindings.count; ++i)
            buttons.push(bindings.itemAt(i))
        return buttons.concat([reset, done])
    }

    function useLayout(layout, saved) {
        capturing = -1
        feedback = player.useKeyLayout(layout) || saved
    }

    function revealBinding() {
        const view = scroll.contentItem as Flickable
        if (!view || !opened)
            return
        for (let i = 0; i < bindings.count; ++i) {
            const button = bindings.itemAt(i)
            if (button && button.activeFocus) {
                const bottom = button.y + button.height + 2 * Theme.space
                view.contentY = Math.max(0, Math.min(button.y, Math.max(view.contentY, bottom - view.height)))
                return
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
            color: Theme.secondary
            wrapMode: Text.WordWrap
            text: editor.capturing >= 0
                ? qsTr("Press a letter, digit, arrow, Space or Enter for %1. Esc cancels.").arg(editor.names[editor.capturing])
                : editor.feedback || qsTr("Choose a control, then press a key. Used keys swap controls. Changes save immediately.")
            Accessible.role: Accessible.Paragraph
            onTextChanged: if (editor.opened) Accessible.announce(text, Accessible.Polite)
        }
        Flow {
            Layout.fillWidth: true
            spacing: Theme.space
            PlayerButton {
                id: leftHand
                objectName: "leftHandKeys"
                width: Math.min(implicitWidth, parent ? parent.width : implicitWidth)
                text: qsTr("Left-hand keys")
                Accessible.description: qsTr("Stick on W A S D, A on Space, C buttons on T F G H, Start on R")
                onClicked: editor.useLayout(PlayerModel.LeftHandKeys,
                    qsTr("Left-hand keys chosen: stick on W A S D, A on Space, B on E, Z on Q, C buttons on T F G H, Start on R."))
            }
            PlayerButton {
                id: rightHand
                objectName: "rightHandKeys"
                width: Math.min(implicitWidth, parent ? parent.width : implicitWidth)
                text: qsTr("Right-hand keys")
                Accessible.description: qsTr("Stick on I J K L, A on Space, C buttons on Y G H B, Start on Enter")
                onClicked: editor.useLayout(PlayerModel.RightHandKeys,
                    qsTr("Right-hand keys chosen: stick on I J K L, A on Space, B on U, Z on O, C buttons on Y G H B, Start on Enter."))
            }
        }
        ScrollView {
            id: scroll
            Layout.fillWidth: true
            Layout.fillHeight: true
            clip: true
            onAvailableHeightChanged: Qt.callLater(editor.revealBinding)
            onContentHeightChanged: Qt.callLater(editor.revealBinding)
            contentWidth: availableWidth
            contentHeight: grid.implicitHeight + 2 * Theme.space
            ScrollBar.horizontal.policy: ScrollBar.AlwaysOff
            GridLayout {
                id: grid
                // Leave the wider margin on the scroll bar's side.
                x: scroll.mirrored ? 2 * Theme.space : Theme.space
                y: Theme.space
                width: scroll.availableWidth - 3 * Theme.space
                columns: width >= 430 ? 2 : 1
                columnSpacing: 2 * Theme.space
                rowSpacing: 2 * Theme.space
                Repeater {
                    id: bindings
                    model: editor.names.length
                    PlayerButton {
                        required property int index
                        objectName: "keyboardBinding" + index
                        Layout.fillWidth: true
                        primary: editor.capturing === index
                        text: qsTr("%1 · %2").arg(editor.names[index]).arg(editor.player.keyLabels[index])
                        onClicked: {
                            forceActiveFocus(Qt.OtherFocusReason)
                            editor.capturing = index
                        }
                        onActiveFocusChanged: {
                            if (!activeFocus && primary)
                                editor.capturing = -1
                            if (activeFocus)
                                editor.revealBinding()
                        }
                        Keys.onPressed: event => {
                            // A held Space must not activate the button again
                            // after the first press completed capture.
                            if (event.isAutoRepeat) {
                                event.accepted = true
                                return
                            }
                            if (!primary)
                                return
                            event.accepted = true
                            if (event.key !== Qt.Key_Escape) {
                                const error = (event.modifiers & ~Qt.KeypadModifier)
                                    ? qsTr("Use a key without modifiers.") : editor.player.bindKey(index, event.key)
                                editor.feedback = error || qsTr("Saved. Choosing a key already in use swaps the controls.")
                            }
                            editor.capturing = -1
                        }
                    }
                }
            }
        }
        RowLayout {
            Layout.fillWidth: true
            PlayerButton {
                id: reset
                objectName: "resetKeys"
                text: qsTr("Reset all keys")
                onClicked: editor.useLayout(PlayerModel.StandardKeys, qsTr("Default keys restored."))
            }
            Item { Layout.fillWidth: true }
            PlayerButton {
                id: done
                objectName: "closeKeyboard"
                text: qsTr("Done")
                primary: true
                onClicked: editor.close()
            }
        }
    }
}
