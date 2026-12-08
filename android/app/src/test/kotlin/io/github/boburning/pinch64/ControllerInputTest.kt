// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

import android.view.KeyEvent
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Test

class ControllerInputTest {
    @Test
    fun fixtureButtonsComeFromTheDesktopKeys() {
        // Sample 1 and sample 2 buttons of cases/m1-input-video-audio: A + D-Up,
        // then B + L + C-Right.
        val input = ControllerInput()
        input.key(KeyEvent.KEYCODE_X, true)
        input.key(KeyEvent.KEYCODE_T, true)
        assertEquals(Controller(0x8800, 0, 0), input.snapshot())
        input.key(KeyEvent.KEYCODE_X, false)
        input.key(KeyEvent.KEYCODE_T, false)
        listOf(KeyEvent.KEYCODE_C, KeyEvent.KEYCODE_A, KeyEvent.KEYCODE_L).forEach { input.key(it, true) }
        assertEquals(Controller(0x4021, 0, 0), input.snapshot())
    }

    @Test
    fun everyButtonBitHasOneGamepadButtonOrRightStickDirection() {
        val input = ControllerInput()
        listOf(
            KeyEvent.KEYCODE_BUTTON_A, KeyEvent.KEYCODE_BUTTON_B, KeyEvent.KEYCODE_BUTTON_L2,
            KeyEvent.KEYCODE_BUTTON_START, KeyEvent.KEYCODE_DPAD_UP, KeyEvent.KEYCODE_DPAD_DOWN,
            KeyEvent.KEYCODE_DPAD_LEFT, KeyEvent.KEYCODE_DPAD_RIGHT, KeyEvent.KEYCODE_BUTTON_L1,
            KeyEvent.KEYCODE_BUTTON_R1,
        ).forEach { input.key(it, true) }
        assertEquals(0xFF30, input.snapshot().buttons)
        input.axes(0f, 0f, 1f, -1f)
        // Right stick right and up: C-Right and C-Up.
        assertEquals(0xFF30 or 0x0001 or 0x0008, input.snapshot().buttons)
        input.axes(0f, 0f, -1f, 1f)
        assertEquals(0xFF30 or 0x0002 or 0x0004, input.snapshot().buttons)
    }

    @Test
    fun theStickIsUpPositiveAndSaturates() {
        val input = ControllerInput()
        // Android's Y axis points down; the controller's points up.
        input.axes(0.5f, -1f, 0f, 0f)
        assertEquals(Controller(0, 63, 127), input.snapshot())
        input.axes(-2f, 2f, 0f, 0f)
        assertEquals(Controller(0, -127, -127), input.snapshot())
    }

    @Test
    fun hatAxesPressTheDPadAndTheTriggerPressesZ() {
        val input = ControllerInput()
        // Android's hat Y points down, like its sticks.
        input.axes(0f, 0f, 0f, 0f, hatX = -1f, hatY = -1f)
        assertEquals(0x0800 or 0x0200, input.snapshot().buttons)
        input.axes(0f, 0f, 0f, 0f, hatX = 1f, hatY = 1f, trigger = 1f)
        assertEquals(0x0400 or 0x0100 or 0x2000, input.snapshot().buttons)
        input.axes(0f, 0f, 0f, 0f, hatX = 0.2f, hatY = -0.2f, trigger = 0.2f)
        assertEquals(0, input.snapshot().buttons)
    }

    @Test
    fun clearingReleasesHeldKeysAndCentresTheAxes() {
        val input = ControllerInput()
        input.key(KeyEvent.KEYCODE_X, true)
        input.axes(1f, 1f, 1f, 1f, hatX = 1f, hatY = 1f, trigger = 1f)
        input.clear()
        assertEquals(Controller(), input.snapshot())
    }

    @Test
    fun otherKeysAreNotTaken() {
        val input = ControllerInput()
        assertFalse(input.key(KeyEvent.KEYCODE_BACK, true))
        assertEquals(Controller(), input.snapshot())
    }
}
