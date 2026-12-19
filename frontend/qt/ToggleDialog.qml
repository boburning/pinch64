// SPDX-License-Identifier: GPL-3.0-or-later
pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts

Dialog {
    id: editor
    required property PlayerModel player
    property int port: 0
    property int mask: 0
    property string feedback: ""
    // Controller button bits in pinch64-host's LATCHABLE_BUTTONS.
    readonly property var names: [qsTr("A"), qsTr("B"), qsTr("Z"), qsTr("Start"),
        qsTr("D-pad up"), qsTr("D-pad down"), qsTr("D-pad left"), qsTr("D-pad right"), qsTr("L"), qsTr("R"),
        qsTr("C up"), qsTr("C down"), qsTr("C left"), qsTr("C right")]
    readonly property var bits: [0x8000, 0x4000, 0x2000, 0x1000, 0x0800, 0x0400, 0x0200, 0x0100,
        0x0020, 0x0010, 0x0008, 0x0004, 0x0002, 0x0001]
    objectName: "toggleDialog"
    modal: true
    focus: true
    padding: 2 * Theme.space
    title: qsTr("Toggle buttons")
    closePolicy: Popup.CloseOnEscape
    onOpened: {
        port = 0
        refresh()
        feedback = player.toggleWarning
        done.forceActiveFocus(Qt.TabFocusReason)
    }

    function refresh() {
        mask = Math.max(0, player.toggleMask(port))
    }

    function actions() {
        const result = []
        for (let i = 0; i < ports.count; ++i)
            result.push(ports.itemAt(i))
        for (let i = 0; i < toggles.count; ++i)
            result.push(toggles.itemAt(i))
        return result.concat([clear, done])
    }

    function choosePort(index) {
        port = index
        refresh()
        feedback = mask ? "" : qsTr("No buttons toggle on controller %1.").arg(index + 1)
    }

    function change(next) {
        const error = player.setToggleMask(port, next)
        refresh()
        feedback = error
        return !error
    }

    function revealFocused() {
        const view = scroll.contentItem as Flickable
        if (!view || !opened)
            return
        for (let i = 0; i < toggles.count; ++i) {
            const button = toggles.itemAt(i)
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
            text: editor.feedback || qsTr("A toggle button stays pressed after you let go, until you press it again. Pausing or leaving the window releases it. Changes save immediately.")
            Accessible.role: Accessible.Paragraph
            onTextChanged: if (editor.opened) Accessible.announce(text, Accessible.Polite)
        }
        Flow {
            Layout.fillWidth: true
            spacing: Theme.space
            Repeater {
                id: ports
                model: 4
                PlayerButton {
                    required property int index
                    readonly property bool selected: editor.port === index
                    objectName: "togglePort" + index
                    width: Math.min(implicitWidth, parent ? parent.width : implicitWidth)
                    primary: selected
                    text: qsTr("Controller %1").arg(index + 1)
                    Accessible.role: Accessible.RadioButton
                    Accessible.checkable: true
                    Accessible.checked: selected
                    onClicked: editor.choosePort(index)
                }
            }
        }
        ScrollView {
            id: scroll
            Layout.fillWidth: true
            Layout.fillHeight: true
            clip: true
            onAvailableHeightChanged: Qt.callLater(editor.revealFocused)
            onContentHeightChanged: Qt.callLater(editor.revealFocused)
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
                    id: toggles
                    model: editor.names.length
                    PlayerButton {
                        required property int index
                        readonly property bool toggled: (editor.mask & editor.bits[index]) !== 0
                        objectName: "toggleButton" + index
                        Layout.fillWidth: true
                        // The state is in the text so it never depends on color.
                        text: toggled ? qsTr("%1 · Toggle").arg(editor.names[index])
                            : qsTr("%1 · Hold").arg(editor.names[index])
                        Accessible.role: Accessible.CheckBox
                        Accessible.name: editor.names[index]
                        Accessible.description: qsTr("Toggle instead of hold")
                        Accessible.checkable: true
                        Accessible.checked: toggled
                        onClicked: {
                            const name = editor.names[index]
                            const turningOn = !toggled
                            if (editor.change(editor.mask ^ editor.bits[index]))
                                editor.feedback = turningOn
                                    ? qsTr("%1 now toggles on controller %2.").arg(name).arg(editor.port + 1)
                                    : qsTr("%1 now needs holding on controller %2.").arg(name).arg(editor.port + 1)
                        }
                        onActiveFocusChanged: if (activeFocus) editor.revealFocused()
                    }
                }
            }
        }
        RowLayout {
            Layout.fillWidth: true
            PlayerButton {
                id: clear
                objectName: "clearToggles"
                Layout.fillWidth: true
                Layout.maximumWidth: implicitWidth
                text: qsTr("Hold all buttons")
                enabled: editor.mask !== 0
                onClicked: {
                    if (editor.change(0))
                        editor.feedback = qsTr("Every button needs holding on controller %1.").arg(editor.port + 1)
                    if (!enabled)
                        done.forceActiveFocus(Qt.TabFocusReason)
                }
            }
            Item { Layout.fillWidth: true }
            PlayerButton {
                id: done
                objectName: "closeToggles"
                text: qsTr("Done")
                primary: true
                onClicked: editor.close()
            }
        }
    }
}
