// SPDX-License-Identifier: GPL-3.0-or-later
pragma Singleton
import QtQuick

QtObject {
    id: theme
    // Native roles from the effective v0.3 interface palette.
    property bool dark: Application.styleHints.colorScheme !== Qt.Light
    // Follow the system contrast preference (Windows contrast themes, the
    // desktop portal on Linux, Increase contrast on macOS).
    property bool highContrast: Application.styleHints.accessibility.contrastPreference === Qt.HighContrast
    // Windows contrast themes choose their own colors. Use them as the
    // platform palette reports them rather than our fixed set.
    readonly property bool systemColors: highContrast && Qt.platform.os === "windows"
    readonly property SystemPalette system: SystemPalette { colorGroup: SystemPalette.Active }
    readonly property SystemPalette systemDisabled: SystemPalette { colorGroup: SystemPalette.Disabled }

    function pick(normalDark, normalLight, contrastDark, contrastLight) {
        return highContrast ? (dark ? contrastDark : contrastLight) : (dark ? normalDark : normalLight)
    }

    readonly property color background: systemColors ? system.window : pick("#1c1920", "#f6f0e6", "#000000", "#ffffff")
    readonly property color header: systemColors ? system.window : pick("#18151c", "#eee6dc", "#000000", "#ffffff")
    readonly property color surface: systemColors ? system.window : pick("#26212b", "#fffaf2", "#000000", "#ffffff")
    readonly property color raised: systemColors ? system.button : pick("#302936", "#fffdfa", "#000000", "#ffffff")
    readonly property color hover: systemColors ? system.button : pick("#39313f", "#efe6dd", "#1f1f1f", "#e6e6e6")
    readonly property color divider: systemColors ? system.windowText : pick("#433b49", "#d2c5c6", "#a0a0a0", "#5f5f5f")
    readonly property color controlLine: systemColors ? system.buttonText : pick("#817386", "#87748c", "#ffffff", "#000000")
    readonly property color text: systemColors ? system.windowText : pick("#f7ecdf", "#28172f", "#ffffff", "#000000")
    readonly property color secondary: systemColors ? system.windowText : pick("#c4b9c7", "#635269", "#ffffff", "#000000")
    readonly property color disabledText: systemColors ? systemDisabled.buttonText : pick("#c4b9c7", "#635269", "#c0c0c0", "#3f3f3f")
    readonly property color action: systemColors ? system.highlight : pick("#ff9179", "#9e2729", "#ffff00", "#00007a")
    readonly property color actionText: systemColors ? system.highlightedText : pick("#24182d", "#ffffff", "#000000", "#ffffff")
    readonly property color focusRing: systemColors ? system.highlight : pick("#ffd06a", "#63246d", "#00ffff", "#5a0090")
    readonly property color selection: systemColors ? system.highlight : pick("#403344", "#efe0ed", "#00ffff", "#00007a")
    readonly property color selectionText: systemColors ? system.highlightedText : pick(text, text, "#000000", "#ffffff")
    readonly property color error: systemColors ? system.windowText : pick("#ffae9a", "#9e2729", "#ff9999", "#9e0000")
    readonly property color gameBackdrop: "#0b0a0e"
    readonly property color gameNote: "#f7ecdf"
    readonly property int space: 8
    readonly property int corner: 8
    readonly property string titleFamily: Qt.fontFamilies().includes("Inter Display") ? "Inter Display" : Application.font.family
}
