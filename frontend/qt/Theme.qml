// SPDX-License-Identifier: GPL-3.0-or-later
pragma Singleton
import QtQuick

QtObject {
    // Native roles from the effective v0.3 interface palette.
    property bool dark: Application.styleHints.colorScheme !== Qt.Light
    readonly property color background: dark ? "#1c1920" : "#f6f0e6"
    readonly property color header: dark ? "#18151c" : "#eee6dc"
    readonly property color surface: dark ? "#26212b" : "#fffaf2"
    readonly property color raised: dark ? "#302936" : "#fffdfa"
    readonly property color hover: dark ? "#39313f" : "#efe6dd"
    readonly property color divider: dark ? "#433b49" : "#d2c5c6"
    readonly property color controlLine: dark ? "#817386" : "#87748c"
    readonly property color text: dark ? "#f7ecdf" : "#28172f"
    readonly property color secondary: dark ? "#c4b9c7" : "#635269"
    readonly property color action: dark ? "#ff9179" : "#9e2729"
    readonly property color actionText: dark ? "#24182d" : "#ffffff"
    readonly property color focusRing: dark ? "#ffd06a" : "#63246d"
    readonly property color selection: dark ? "#403344" : "#efe0ed"
    readonly property color error: dark ? "#ffae9a" : "#9e2729"
    readonly property color gameBackdrop: "#0b0a0e"
    readonly property int space: 8
    readonly property int corner: 8
    readonly property string titleFamily: Qt.fontFamilies().includes("Inter Display") ? "Inter Display" : Application.font.family
}
