// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

import android.view.KeyEvent

/** Controller port 1 for one field: N64 button bits and stick bytes (Y up positive). */
data class Controller(val buttons: Int = 0, val x: Int = 0, val y: Int = 0)

/**
 * Keyboard and gamepad state, sampled once per field. Events arrive on the main
 * thread; the field loop reads [snapshot] from its own thread.
 *
 * Gamepads follow Android's standard layout: A/B, L2 as Z, Start, the D-pad,
 * L1/R1, the left stick, and the right stick as the C buttons. Many gamepads
 * report the D-pad only as hat axes and L2 only as a trigger axis, so those
 * count too. A keyboard uses the desktop adapter's button keys
 * (crates/pinch64-desktop/src/input.rs) by key code, which follows the
 * keyboard's layout; its arrow keys arrive as D-pad key codes, so they press
 * the D-pad here rather than moving the stick.
 */
class ControllerInput {
    private val held = mutableSetOf<Int>()
    private var stickX = 0f
    private var stickY = 0f
    private var rightX = 0f
    private var rightY = 0f
    private var hatX = 0f
    private var hatY = 0f
    private var trigger = 0f

    /** Records a key change; returns false for keys that are not controller input. */
    @Synchronized
    fun key(keyCode: Int, down: Boolean): Boolean {
        if (buttonBit(keyCode) == 0) return false
        if (down) held += keyCode else held -= keyCode
        return true
    }

    /**
     * Gamepad axes in Android's range (sticks and hat -1..1, Y down positive;
     * the L2 trigger 0..1).
     */
    @Synchronized
    fun axes(
        x: Float,
        y: Float,
        rightX: Float,
        rightY: Float,
        hatX: Float = 0f,
        hatY: Float = 0f,
        trigger: Float = 0f,
    ) {
        stickX = x
        stickY = y
        this.rightX = rightX
        this.rightY = rightY
        this.hatX = hatX
        this.hatY = hatY
        this.trigger = trigger
    }

    /**
     * Releases everything: after the window loses focus, key releases and axis
     * changes go elsewhere.
     */
    @Synchronized
    fun clear() {
        held.clear()
        axes(0f, 0f, 0f, 0f)
    }

    @Synchronized
    fun snapshot(): Controller {
        var buttons = held.fold(0) { bits, key -> bits or buttonBit(key) }
        if (rightY < -C_THRESHOLD) buttons = buttons or 0x0008
        if (rightY > C_THRESHOLD) buttons = buttons or 0x0004
        if (rightX < -C_THRESHOLD) buttons = buttons or 0x0002
        if (rightX > C_THRESHOLD) buttons = buttons or 0x0001
        if (hatY < -AXIS_THRESHOLD) buttons = buttons or 0x0800
        if (hatY > AXIS_THRESHOLD) buttons = buttons or 0x0400
        if (hatX < -AXIS_THRESHOLD) buttons = buttons or 0x0200
        if (hatX > AXIS_THRESHOLD) buttons = buttons or 0x0100
        if (trigger > AXIS_THRESHOLD) buttons = buttons or 0x2000
        return Controller(buttons, stickByte(stickX), stickByte(-stickY))
    }

    companion object {
        /** Right-stick deflection that presses a C button. */
        const val C_THRESHOLD = 0.5f

        /** Hat or trigger value that presses the D-pad direction or Z. */
        const val AXIS_THRESHOLD = 0.5f

        /** -1..1 to the controller's stick byte, full deflection 127. */
        fun stickByte(value: Float): Int = (value.coerceIn(-1f, 1f) * 127f).toInt()

        /** The N64 button bit a key presses, or 0. */
        fun buttonBit(keyCode: Int): Int = when (keyCode) {
            KeyEvent.KEYCODE_BUTTON_A, KeyEvent.KEYCODE_X -> 0x8000
            KeyEvent.KEYCODE_BUTTON_B, KeyEvent.KEYCODE_C -> 0x4000
            KeyEvent.KEYCODE_BUTTON_L2, KeyEvent.KEYCODE_Z -> 0x2000
            KeyEvent.KEYCODE_BUTTON_START, KeyEvent.KEYCODE_ENTER -> 0x1000
            KeyEvent.KEYCODE_DPAD_UP, KeyEvent.KEYCODE_T -> 0x0800
            KeyEvent.KEYCODE_DPAD_DOWN, KeyEvent.KEYCODE_G -> 0x0400
            KeyEvent.KEYCODE_DPAD_LEFT, KeyEvent.KEYCODE_F -> 0x0200
            KeyEvent.KEYCODE_DPAD_RIGHT, KeyEvent.KEYCODE_H -> 0x0100
            KeyEvent.KEYCODE_BUTTON_L1, KeyEvent.KEYCODE_A -> 0x0020
            KeyEvent.KEYCODE_BUTTON_R1, KeyEvent.KEYCODE_S -> 0x0010
            KeyEvent.KEYCODE_I -> 0x0008
            KeyEvent.KEYCODE_K -> 0x0004
            KeyEvent.KEYCODE_J -> 0x0002
            KeyEvent.KEYCODE_L -> 0x0001
            else -> 0
        }
    }
}
