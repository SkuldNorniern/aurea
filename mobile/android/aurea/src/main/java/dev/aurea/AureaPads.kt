package dev.aurea

import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent

/** Game controllers: each pad's buttons and axes, sent whole to [send] on every change. */
internal class AureaPads(private val send: (id: Int, name: String?, buttons: Int, axes: FloatArray?) -> Unit) {

    private class Pad(val name: String, val rightOnZ: Boolean) {
        var keys = 0
        var hat = 0
        var keyTriggers = 0
        val sticks = FloatArray(4)
        val triggers = FloatArray(2)
    }

    private val pads = HashMap<Int, Pad>()

    /** Picks up the pads there are now and lets go of the rest. */
    fun refresh() {
        val now = InputDevice.getDeviceIds().filter { isPad(InputDevice.getDevice(it)) }.toSet()
        for (id in pads.keys - now) {
            pads.remove(id)
            send(id, null, 0, null)
        }
        for (id in now) {
            if (id in pads) continue
            val device = InputDevice.getDevice(id) ?: continue
            val pad = Pad(device.name, device.getMotionRange(MotionEvent.AXIS_Z) != null)
            pads[id] = pad
            send(id, pad)
        }
    }

    /** Everything up, for when the app leaves the screen and stops hearing releases. */
    fun release() {
        for ((id, pad) in pads) {
            pad.keys = 0
            pad.hat = 0
            pad.keyTriggers = 0
            pad.sticks.fill(0f)
            pad.triggers.fill(0f)
            send(id, pad)
        }
    }

    /** A pad's button; false for keys that are not a pad's. */
    fun key(event: KeyEvent): Boolean {
        val id = event.deviceId
        val pad = pads[id] ?: return false
        val pressed = when (event.action) {
            KeyEvent.ACTION_DOWN -> true
            KeyEvent.ACTION_UP -> false
            else -> return true
        }
        val trigger = TRIGGER_KEYS.indexOf(event.keyCode)
        if (trigger >= 0) {
            pad.keyTriggers = flip(pad.keyTriggers, 1 shl trigger, pressed)
        } else {
            val bit = BUTTON_KEYS.indexOf(event.keyCode)
            if (bit < 0) return false
            pad.keys = flip(pad.keys, 1 shl bit, pressed)
        }
        send(id, pad)
        return true
    }

    /** A pad's sticks, triggers and hat; false for motion that is not a pad's. */
    fun motion(event: MotionEvent): Boolean {
        if (!event.isFromSource(InputDevice.SOURCE_JOYSTICK) || event.actionMasked != MotionEvent.ACTION_MOVE) {
            return false
        }
        val id = event.deviceId
        val pad = pads[id] ?: return false
        val axis = { a: Int -> event.getAxisValue(a) }
        // up is positive in Aurea, down on Android.
        pad.sticks[0] = axis(MotionEvent.AXIS_X)
        pad.sticks[1] = -axis(MotionEvent.AXIS_Y)
        pad.sticks[2] = axis(if (pad.rightOnZ) MotionEvent.AXIS_Z else MotionEvent.AXIS_RX)
        pad.sticks[3] = -axis(if (pad.rightOnZ) MotionEvent.AXIS_RZ else MotionEvent.AXIS_RY)
        pad.triggers[0] = maxOf(axis(MotionEvent.AXIS_LTRIGGER), axis(MotionEvent.AXIS_BRAKE))
        pad.triggers[1] = maxOf(axis(MotionEvent.AXIS_RTRIGGER), axis(MotionEvent.AXIS_GAS))
        val x = axis(MotionEvent.AXIS_HAT_X)
        val y = axis(MotionEvent.AXIS_HAT_Y)
        pad.hat = (if (y < -0.5f) UP else 0) or (if (y > 0.5f) DOWN else 0) or
            (if (x < -0.5f) LEFT else 0) or (if (x > 0.5f) RIGHT else 0)
        send(id, pad)
        return true
    }

    private fun send(id: Int, pad: Pad) {
        val axes = floatArrayOf(
            pad.sticks[0],
            pad.sticks[1],
            pad.sticks[2],
            pad.sticks[3],
            if (pad.keyTriggers and 1 != 0) 1f else pad.triggers[0],
            if (pad.keyTriggers and 2 != 0) 1f else pad.triggers[1],
        )
        send(id, pad.name, pad.keys or pad.hat, axes)
    }

    private companion object {
        /** In `PadButton`'s order: a key's index is its bit. */
        val BUTTON_KEYS = intArrayOf(
            KeyEvent.KEYCODE_BUTTON_A,
            KeyEvent.KEYCODE_BUTTON_B,
            KeyEvent.KEYCODE_BUTTON_X,
            KeyEvent.KEYCODE_BUTTON_Y,
            KeyEvent.KEYCODE_BUTTON_L1,
            KeyEvent.KEYCODE_BUTTON_R1,
            KeyEvent.KEYCODE_BUTTON_THUMBL,
            KeyEvent.KEYCODE_BUTTON_THUMBR,
            KeyEvent.KEYCODE_BUTTON_SELECT,
            KeyEvent.KEYCODE_BUTTON_START,
            KeyEvent.KEYCODE_BUTTON_MODE,
            KeyEvent.KEYCODE_DPAD_UP,
            KeyEvent.KEYCODE_DPAD_DOWN,
            KeyEvent.KEYCODE_DPAD_LEFT,
            KeyEvent.KEYCODE_DPAD_RIGHT,
        )
        val TRIGGER_KEYS = intArrayOf(KeyEvent.KEYCODE_BUTTON_L2, KeyEvent.KEYCODE_BUTTON_R2)

        const val UP = 1 shl 11
        const val DOWN = 1 shl 12
        const val LEFT = 1 shl 13
        const val RIGHT = 1 shl 14

        fun isPad(device: InputDevice?): Boolean {
            if (device == null || device.isVirtual) return false
            val sources = device.sources
            return sources and InputDevice.SOURCE_GAMEPAD == InputDevice.SOURCE_GAMEPAD ||
                sources and InputDevice.SOURCE_JOYSTICK == InputDevice.SOURCE_JOYSTICK
        }

        fun flip(bits: Int, bit: Int, on: Boolean): Int = if (on) bits or bit else bits and bit.inv()
    }
}
