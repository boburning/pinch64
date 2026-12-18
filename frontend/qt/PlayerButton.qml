// SPDX-License-Identifier: GPL-3.0-or-later
import QtQuick
import QtQuick.Controls.Basic

Button {
    id: control
    property bool primary: false
    property alias wrapMode: label.wrapMode
    implicitHeight: Math.max(42, implicitContentHeight + topPadding + bottomPadding)
    leftPadding: 2 * Theme.space
    rightPadding: 2 * Theme.space
    topPadding: Theme.space
    bottomPadding: Theme.space
    hoverEnabled: true
    Accessible.role: Accessible.Button
    Accessible.name: text
    font.weight: Font.DemiBold

    contentItem: Text {
        id: label
        text: control.text
        font: control.font
        color: !control.enabled ? Theme.disabledText : control.primary ? Theme.actionText
            : control.down ? Theme.selectionText : Theme.text
        verticalAlignment: Text.AlignVCenter
        horizontalAlignment: Text.AlignHCenter
        // Large text or a long translation wraps when the row is too narrow.
        wrapMode: Text.Wrap
    }

    background: Rectangle {
        radius: Theme.corner
        color: {
            if (!control.enabled)
                return Theme.background
            if (control.primary)
                return control.down ? Qt.darker(Theme.action, 1.1) : control.hovered ? Qt.lighter(Theme.action, 1.08) : Theme.action
            return control.down ? Theme.selection : control.hovered ? Theme.hover : Theme.raised
        }
        border.color: control.primary && control.enabled ? color : control.enabled ? Theme.controlLine : Theme.divider

        Rectangle {
            objectName: "focusRing"
            anchors.fill: parent
            anchors.margins: -4
            color: "transparent"
            radius: parent.radius + 4
            border.width: 2
            border.color: Theme.focusRing
            visible: control.activeFocus
        }
    }
}
