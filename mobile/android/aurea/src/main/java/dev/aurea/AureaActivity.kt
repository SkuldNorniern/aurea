package dev.aurea

import android.content.res.Configuration
import android.os.PowerManager
import android.provider.Settings
import android.content.IntentFilter
import android.content.ClipDescription
import android.content.Context
import android.content.BroadcastReceiver
import android.app.ActivityManager
import android.annotation.SuppressLint
import android.app.Activity
import android.app.AlertDialog
import android.content.ActivityNotFoundException
import android.content.Intent
import android.hardware.input.InputManager
import android.net.Uri
import android.os.Build
import android.os.LocaleList
import android.os.Bundle
import android.os.SystemClock
import android.util.Log
import android.view.Choreographer
import android.view.DragEvent
import android.view.HapticFeedbackConstants
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.RoundedCorner
import android.view.Surface
import android.view.SurfaceHolder
import android.view.View
import android.view.ViewConfiguration
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.window.OnBackInvokedDispatcher

/**
 * The Activity an Aurea app runs in. Subclass it, name the native library in [library], and
 * define `aurea_main` in Rust, which calls `aurea::android::run`.
 */
abstract class AureaActivity :
    Activity(),
    SurfaceHolder.Callback,
    Choreographer.FrameCallback,
    AureaSurface.Typed {

    /** `my_app` for `libmy_app.so`. */
    protected abstract val library: String

    private var hasSurface = false
    private var frameQueued = false
    private var inFrame = false
    private var frameWanted = false
    private var lightBars: Boolean? = null
    private lateinit var surface: AureaSurface
    private var highFrameRate = false
    private lateinit var files: AureaFiles
    private val pads = AureaPads { id, name, buttons, axes -> nativePad(id, name, buttons, axes) }
    private val devices = object : InputManager.InputDeviceListener {
        override fun onInputDeviceAdded(id: Int) = devicesMoved()
        override fun onInputDeviceRemoved(id: Int) = devicesMoved()
        override fun onInputDeviceChanged(id: Int) = devicesMoved()
    }

    private fun devicesMoved() {
        sendKeyboard()
        pads.refresh()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        openFrom(intent)
    }

    /** A view, edit or share of a document: copied in off this thread, then handed over. */
    @Suppress("DEPRECATION")
    private fun openFrom(intent: Intent?) {
        val uri = when (intent?.action) {
            Intent.ACTION_VIEW, Intent.ACTION_EDIT -> intent.data
            Intent.ACTION_SEND -> intent.getParcelableExtra<Uri>(Intent.EXTRA_STREAM)
            else -> null
        } ?: return
        Thread {
            try {
                val path = files.copyInOne(uri)
                runOnUiThread { nativeOpened(path) }
            } catch (e: Exception) {
                Log.w("aurea", "could not open $uri: $e")
            }
        }.start()
    }

    /** Total memory, the app's limit, thermal status and battery saving, for Rust's `device()`. */
    @Suppress("unused")
    fun deviceFromNative(): LongArray {
        val activities = getSystemService(ACTIVITY_SERVICE) as ActivityManager
        val memory = ActivityManager.MemoryInfo()
        activities.getMemoryInfo(memory)
        val power = getSystemService(POWER_SERVICE) as PowerManager
        val thermal = if (Build.VERSION.SDK_INT >= 29) power.currentThermalStatus else 0
        return longArrayOf(
            memory.totalMem,
            activities.memoryClass.toLong() * 1024 * 1024,
            thermal.toLong(),
            if (power.isPowerSaveMode) 1 else 0,
        )
    }

    private val batterySaving = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) = nativeDeviceChanged()
    }

    /** The thermal status last heard; the listener is called with the current one on joining. */
    private var thermal = -1

    private val heat by lazy {
        if (Build.VERSION.SDK_INT >= 29) {
            PowerManager.OnThermalStatusChangedListener { status ->
                if (thermal != -1 && status != thermal) nativeDeviceChanged()
                thermal = status
            }
        } else {
            null
        }
    }

    private fun watchDevice(on: Boolean) {
        val power = getSystemService(POWER_SERVICE) as PowerManager
        if (on) {
            registerReceiver(batterySaving, IntentFilter(PowerManager.ACTION_POWER_SAVE_MODE_CHANGED))
        } else {
            unregisterReceiver(batterySaving)
        }
        if (Build.VERSION.SDK_INT >= 29) {
            heat?.let {
                if (on) power.addThermalStatusListener(it) else power.removeThermalStatusListener(it)
            }
        }
    }

    private fun sendKeyboard() {
        nativeHardKeyboard(InputDevice.getDeviceIds().any { id ->
            val device = InputDevice.getDevice(id)
            device != null && !device.isVirtual &&
                device.keyboardType == InputDevice.KEYBOARD_TYPE_ALPHABETIC
        })
    }

    /** Gesture insets, corner radii, then each cutout as x, y, width and height. */
    @android.annotation.TargetApi(Build.VERSION_CODES.R)
    private fun screenShape(insets: WindowInsets): FloatArray {
        val gestures = insets.getInsets(WindowInsets.Type.systemGestures())
        val values = arrayListOf(
            gestures.left.toFloat(),
            gestures.top.toFloat(),
            gestures.right.toFloat(),
            gestures.bottom.toFloat(),
        )
        for (position in CORNERS) {
            val radius = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                insets.getRoundedCorner(position)?.radius ?: 0
            } else {
                0
            }
            values.add(radius.toFloat())
        }
        insets.displayCutout?.boundingRects?.forEach { rect ->
            values.add(rect.left.toFloat())
            values.add(rect.top.toFloat())
            values.add(rect.width().toFloat())
            values.add(rect.height().toFloat())
        }
        return values.toFloatArray()
    }

    @SuppressLint("ClickableViewAccessibility")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        current = this
        watchDevice(true)
        System.loadLibrary(library)
        files = AureaFiles(this)
        val view = AureaSurface(this, this)
        surface = view
        setContentView(view)
        nativeCreate(this)
        nativeAccessibilityView(view)
        getSystemService(InputManager::class.java).registerInputDeviceListener(devices, null)
        devicesMoved()
        if (savedInstanceState == null) openFrom(intent)
        view.holder.addCallback(this)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            onBackInvokedDispatcher.registerOnBackInvokedCallback(OnBackInvokedDispatcher.PRIORITY_DEFAULT) {
                if (!nativeBack()) moveTaskToBack(true)
            }
        }
        view.setOnApplyWindowInsetsListener { _, insets ->
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                val bars = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout())
                nativeInsets(bars.left.toFloat(), bars.top.toFloat(), bars.right.toFloat(), bars.bottom.toFloat())
                nativeScreenShape(screenShape(insets))
                nativeKeyboard(insets.getInsets(WindowInsets.Type.ime()).bottom.toFloat())
                requestFrame()
            }
            insets
        }
        view.setOnDragListener { _, event -> dragged(event) }
        view.setOnTouchListener { _, event ->
            if (isMouse(event)) {
                mouseTouch(event)
                requestFrame()
                return@setOnTouchListener true
            }
            // pen samples arrive as they happen.
            if (event.actionMasked == MotionEvent.ACTION_DOWN && isPen(event)) {
                view.requestUnbufferedDispatch(event)
            }
            pointers(event)
            requestFrame()
            true
        }
        view.setOnGenericMotionListener { _, event ->
            val action = event.actionMasked
            if (pads.motion(event)) return@setOnGenericMotionListener true
            if (isMouse(event)) {
                val used = mouseMotion(event)
                if (used) requestFrame()
                return@setOnGenericMotionListener used
            }
            if (action == MotionEvent.ACTION_BUTTON_PRESS && isPen(event) && event.actionButton and PEN_BUTTONS != 0) {
                nativePenTap()
                requestFrame()
                return@setOnGenericMotionListener true
            }
            val hover = action == MotionEvent.ACTION_HOVER_ENTER ||
                action == MotionEvent.ACTION_HOVER_MOVE ||
                action == MotionEvent.ACTION_HOVER_EXIT
            if (hover) {
                val phase = if (action == MotionEvent.ACTION_HOVER_EXIT) EXIT else HOVER
                for (i in 0 until event.pointerCount) pointer(phase, event, i, -1)
                requestFrame()
            }
            hover
        }
    }

    private fun pointers(event: MotionEvent) {
        val index = event.actionIndex
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN -> pointer(DOWN, event, index, -1)
            MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP ->
                pointer(if (isPalm(event)) CANCEL else UP, event, index, -1)
            MotionEvent.ACTION_MOVE -> {
                for (h in 0 until event.historySize) {
                    for (i in 0 until event.pointerCount) pointer(MOVE, event, i, h)
                }
                for (i in 0 until event.pointerCount) pointer(MOVE, event, i, -1)
            }
            MotionEvent.ACTION_CANCEL -> for (i in 0 until event.pointerCount) pointer(CANCEL, event, i, -1)
        }
    }

    /** Files another app drags in: copied in off this thread, then handed over where they fell. */
    private fun dragged(event: DragEvent): Boolean {
        when (event.action) {
            DragEvent.ACTION_DRAG_STARTED -> {
                val about = event.clipDescription ?: return false
                return (0 until about.mimeTypeCount).any { about.getMimeType(it) !in TEXT_DRAGS }
            }
            DragEvent.ACTION_DROP -> {
                val clip = event.clipData ?: return false
                val uris = (0 until clip.itemCount).mapNotNull { clip.getItemAt(it).uri }
                if (uris.isEmpty()) return false
                val grant = requestDragAndDropPermissions(event)
                val x = event.x
                val y = event.y
                Thread {
                    try {
                        val paths = files.copyIn(uris)
                        runOnUiThread {
                            nativeDropped(paths.toTypedArray(), x, y)
                            requestFrame()
                        }
                    } catch (e: Exception) {
                        Log.w("aurea", "could not take the dropped files: $e")
                    } finally {
                        runOnUiThread { grant?.release() }
                    }
                }.start()
            }
        }
        return true
    }

    private fun isMouse(event: MotionEvent): Boolean =
        event.isFromSource(InputDevice.SOURCE_MOUSE) && event.getToolType(0) == MotionEvent.TOOL_TYPE_MOUSE

    /** A press with no button said, as `input mouse tap` sends, stands for the primary one. */
    private var bareMousePress = false

    /** Drags; presses come as button events, except a bare one. */
    private fun mouseTouch(event: MotionEvent) {
        val x = event.x
        val y = event.y
        val meta = event.metaState
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> if (event.buttonState == 0) {
                bareMousePress = true
                nativeMouse(MOUSE_PRESS, x, y, MotionEvent.BUTTON_PRIMARY, MotionEvent.BUTTON_PRIMARY, meta)
            }
            MotionEvent.ACTION_MOVE -> {
                val held = if (bareMousePress) MotionEvent.BUTTON_PRIMARY else event.buttonState
                nativeMouse(MOUSE_MOVE, x, y, 0, held, meta)
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> if (bareMousePress) {
                bareMousePress = false
                nativeMouse(MOUSE_RELEASE, x, y, MotionEvent.BUTTON_PRIMARY, 0, meta)
            }
        }
    }

    /** Buttons, hover and the wheel. */
    private fun mouseMotion(event: MotionEvent): Boolean {
        val x = event.x
        val y = event.y
        val meta = event.metaState
        when (event.actionMasked) {
            MotionEvent.ACTION_BUTTON_PRESS ->
                nativeMouse(MOUSE_PRESS, x, y, event.actionButton, event.buttonState, meta)
            MotionEvent.ACTION_BUTTON_RELEASE ->
                nativeMouse(MOUSE_RELEASE, x, y, event.actionButton, event.buttonState, meta)
            MotionEvent.ACTION_HOVER_ENTER, MotionEvent.ACTION_HOVER_MOVE ->
                nativeMouse(MOUSE_MOVE, x, y, 0, event.buttonState, meta)
            MotionEvent.ACTION_HOVER_EXIT -> nativeMouse(MOUSE_EXIT, x, y, 0, 0, meta)
            MotionEvent.ACTION_SCROLL -> nativeWheel(
                event.getAxisValue(MotionEvent.AXIS_HSCROLL),
                event.getAxisValue(MotionEvent.AXIS_VSCROLL),
                x,
                y,
                meta,
            )
            else -> return false
        }
        return true
    }

    private fun isPen(event: MotionEvent): Boolean {
        val tool = toolOf(event, event.actionIndex)
        return tool == MotionEvent.TOOL_TYPE_STYLUS || tool == MotionEvent.TOOL_TYPE_ERASER
    }

    /** Some pens come as a finger from a stylus-only source. Touch screens can say both. */
    private fun toolOf(event: MotionEvent, i: Int): Int {
        val tool = event.getToolType(i)
        val finger = tool == MotionEvent.TOOL_TYPE_FINGER || tool == MotionEvent.TOOL_TYPE_UNKNOWN
        val stylus = event.isFromSource(InputDevice.SOURCE_STYLUS) &&
            !event.isFromSource(InputDevice.SOURCE_TOUCHSCREEN)
        return if (finger && stylus) MotionEvent.TOOL_TYPE_STYLUS else tool
    }

    /** Lifted pointer the system took for a palm. */
    private fun isPalm(event: MotionEvent): Boolean =
        Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            (event.flags and MotionEvent.FLAG_CANCELED) != 0

    /** `h` < 0 is the current reading. */
    private fun pointer(phase: Int, event: MotionEvent, i: Int, h: Int) {
        val now = SystemClock.uptimeMillis()
        val current = h < 0
        val axis = { a: Int -> if (current) event.getAxisValue(a, i) else event.getHistoricalAxisValue(a, i, h) }
        nativePointer(
            phase,
            event.getPointerId(i),
            toolOf(event, i),
            if (current) event.getX(i) else event.getHistoricalX(i, h),
            if (current) event.getY(i) else event.getHistoricalY(i, h),
            if (current) event.getPressure(i) else event.getHistoricalPressure(i, h),
            axis(MotionEvent.AXIS_TILT),
            axis(MotionEvent.AXIS_ORIENTATION),
            (event.buttonState and PEN_BUTTONS) != 0,
            (now - if (current) event.eventTime else event.getHistoricalEventTime(h)) / 1000.0,
        )
    }

    override fun onStart() {
        super.onStart()
        if (current === this) nativeLifecycle(RESTORED)
    }

    override fun onResume() {
        super.onResume()
        if (current === this) nativeLifecycle(FOCUSED)
        requestFrame()
    }

    override fun onPause() {
        pads.release()
        if (current === this) nativeLifecycle(UNFOCUSED)
        super.onPause()
    }

    override fun onStop() {
        if (current === this) nativeLifecycle(MINIMIZED)
        super.onStop()
    }

    /** Night mode switched, when the app keeps its Activity through `uiMode` changes. */
    override fun onConfigurationChanged(config: Configuration) {
        super.onConfigurationChanged(config)
        if (current === this) nativeLifecycle(APPEARANCE)
    }

    override fun onTrimMemory(level: Int) {
        super.onTrimMemory(level)
        nativeTrimMemory(level)
    }

    override fun onDestroy() {
        watchDevice(false)
        getSystemService(InputManager::class.java).unregisterInputDeviceListener(devices)
        if (current === this) {
            current = null
            nativeDestroy(isFinishing)
        }
        super.onDestroy()
    }

    override fun surfaceCreated(holder: SurfaceHolder) {}

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
        nativeSurfaceChanged(holder.surface, width, height, resources.displayMetrics.density)
        hasSurface = true
        applyFrameRate()
        requestFrame()
    }

    override fun surfaceDestroyed(holder: SurfaceHolder) {
        hasSurface = false
        if (current === this) nativeSurfaceDestroyed()
    }

    override fun pad(event: KeyEvent): Boolean = pads.key(event)

    override fun key(code: Int, pressed: Boolean, meta: Int) {
        nativeKey(code, pressed, meta)
        requestFrame()
    }

    override fun text(text: String) {
        nativeText(text)
        requestFrame()
    }

    override fun preedit(text: String, cursor: Int) {
        nativePreedit(text, cursor)
        requestFrame()
    }

    /** From any thread. */
    @Suppress("unused")
    fun showKeyboardFromNative(show: Boolean) {
        runOnUiThread { surface.showKeyboard(show) }
    }

    /** Hertz. */
    @Suppress("unused", "DEPRECATION")
    fun refreshRateFromNative(): Float =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) display?.refreshRate ?: 0f
        else windowManager.defaultDisplay.refreshRate

    /** Top rate while [high], system pacing otherwise; false where the system has no such ask. */
    @Suppress("unused")
    fun setHighFrameRateFromNative(high: Boolean): Boolean {
        runOnUiThread {
            highFrameRate = high
            applyFrameRate()
        }
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.R
    }

    private fun applyFrameRate() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return
        val top = display?.supportedModes?.maxOfOrNull { it.refreshRate } ?: 0f
        val target = surface.holder.surface
        if (target.isValid) {
            target.setFrameRate(if (highFrameRate) top else 0f, Surface.FRAME_RATE_COMPATIBILITY_DEFAULT)
        }
    }

    @Suppress("unused")
    fun pickFilesFromNative(extensions: Array<String>, multiple: Boolean, id: Long): Boolean =
        files.pick(extensions, multiple, id)

    @Suppress("unused")
    fun exportFilesFromNative(paths: Array<String>, id: Long): Boolean = files.export(paths, id)

    @Suppress("unused")
    fun shareFilesFromNative(paths: Array<String>): Boolean = files.share(paths)

    @Suppress("unused")
    fun clipboardTextFromNative(): String? = files.clipboardText()

    @Suppress("unused")
    fun setClipboardTextFromNative(text: String) = files.setClipboardText(text)

    @Suppress("unused")
    fun clipboardPngFromNative(max: Long): ByteArray? = files.clipboardPng(max)

    @Suppress("unused")
    fun setClipboardPngFromNative(png: ByteArray): Boolean = files.setClipboardPng(png)

    /**
     * Buttons: 0 OK, 1 OK and Cancel, 2 Yes and No, 3 Save, Discard and Cancel. Each answers with
     * the code of `MessageChoice` in Rust. Not dismissable, so one button always answers.
     */
    @Suppress("unused")
    fun alertFromNative(title: String, message: String, buttons: Int, id: Long): Boolean {
        if (isFinishing) return false
        val ok = getString(android.R.string.ok) to 0
        val cancel = getString(android.R.string.cancel) to 1
        // the platform has no shared words for save and discard.
        val (positive, neutral, negative) = when (buttons) {
            1 -> listOf(ok, null, cancel)
            2 -> listOf(getString(android.R.string.yes) to 2, null, getString(android.R.string.no) to 3)
            3 -> listOf("Save" to 4, "Discard" to 5, cancel)
            else -> listOf(ok, null, null)
        }
        val dialog = AlertDialog.Builder(this)
            .setTitle(title)
            .setMessage(message)
            .setCancelable(false)
        positive?.let { (label, code) -> dialog.setPositiveButton(label) { _, _ -> nativeAlertDone(id, code) } }
        neutral?.let { (label, code) -> dialog.setNeutralButton(label) { _, _ -> nativeAlertDone(id, code) } }
        negative?.let { (label, code) -> dialog.setNegativeButton(label) { _, _ -> nativeAlertDone(id, code) } }
        dialog.show()
        return true
    }

    @Deprecated("Android 13 and later use the callback from onCreate")
    @Suppress("DEPRECATION")
    override fun onBackPressed() {
        if (!nativeBack()) super.onBackPressed()
    }

    @Deprecated("Activity has no replacement without androidx")
    @Suppress("DEPRECATION")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (!files.result(requestCode, resultCode, data)) {
            super.onActivityResult(requestCode, resultCode, data)
        }
    }

    /** From any thread, in device pixels. */
    @Suppress("unused")
    fun setTextAreaFromNative(x: Float, y: Float, width: Float, height: Float) {
        runOnUiThread { surface.setTextArea(x, y, width, height) }
    }

    /** Night mode on. */
    @Suppress("unused")
    fun darkFromNative(): Boolean =
        (resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK) == Configuration.UI_MODE_NIGHT_YES

    /** The animator duration scale is zero: the user turned animations off. */
    @Suppress("unused")
    fun reducedMotionFromNative(): Boolean =
        Settings.Global.getFloat(contentResolver, Settings.Global.ANIMATOR_DURATION_SCALE, 1f) == 0f

    /** The system's double tap timeout, in ms. */
    @Suppress("unused")
    fun doubleClickMsFromNative(): Int = ViewConfiguration.getDoubleTapTimeout()

    /** From any thread. */
    @Suppress("unused")
    fun focusFromNative() {
        runOnUiThread { surface.requestFocus() }
    }

    /** A short tap, for `ng_platform_beep`. From any thread. */
    @Suppress("unused")
    fun beepFromNative() {
        runOnUiThread { surface.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP) }
    }

    /** The system's languages, most preferred first, as comma-separated BCP 47 tags. */
    @Suppress("unused")
    fun localesFromNative(): String = LocaleList.getDefault().toLanguageTags()

    /** False when no app handles it. */
    @Suppress("unused")
    fun openUrlFromNative(url: String): Boolean = try {
        startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)))
        true
    } catch (_: ActivityNotFoundException) {
        false
    }

    fun requestFrame() {
        if (inFrame) frameWanted = true
        if (hasSurface && !frameQueued) {
            frameQueued = true
            Choreographer.getInstance().postFrameCallback(this)
        }
    }

    /** From any thread. */
    @Suppress("unused")
    fun requestFrameFromNative() {
        runOnUiThread { requestFrame() }
    }

    override fun doFrame(frameTimeNanos: Long) {
        frameQueued = false
        // the next callback goes in before the work, so a frame that runs long still lands on
        // the next vsync after it, not one later; it comes back out when nothing more is wanted.
        requestFrame()
        frameWanted = false
        inFrame = true
        val more = try {
            hasSurface && nativeFrame()
        } finally {
            inFrame = false
        }
        updateBars()
        if (!more && !frameWanted && frameQueued) {
            Choreographer.getInstance().removeFrameCallback(this)
            frameQueued = false
        }
    }

    private fun updateBars() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return
        val light = nativeLightTheme()
        if (light == lightBars) return
        lightBars = light
        val mask = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS or
            WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS
        window.insetsController?.setSystemBarsAppearance(if (light) mask else 0, mask)
    }

    private companion object {
        // a reopened app's new Activity can start before the old one has stopped; native state
        // belongs to the newest.
        var current: AureaActivity? = null

        val CORNERS = intArrayOf(
            RoundedCorner.POSITION_TOP_LEFT,
            RoundedCorner.POSITION_TOP_RIGHT,
            RoundedCorner.POSITION_BOTTOM_RIGHT,
            RoundedCorner.POSITION_BOTTOM_LEFT,
        )

        // Rust reads these.
        // pens differ in which button their side switch reports.
        const val PEN_BUTTONS = MotionEvent.BUTTON_STYLUS_PRIMARY or
            MotionEvent.BUTTON_STYLUS_SECONDARY or MotionEvent.BUTTON_SECONDARY

        const val DOWN = 0
        const val UP = 1
        const val MOVE = 2
        const val CANCEL = 3
        const val HOVER = 4
        const val EXIT = 5

        /** Drags of text, which are not files. */
        val TEXT_DRAGS = setOf(
            ClipDescription.MIMETYPE_TEXT_PLAIN,
            ClipDescription.MIMETYPE_TEXT_HTML,
            ClipDescription.MIMETYPE_TEXT_INTENT,
        )

        // Rust reads these.
        const val MOUSE_MOVE = 0
        const val MOUSE_PRESS = 1
        const val MOUSE_RELEASE = 2
        const val MOUSE_EXIT = 3

        // Rust reads these.
        const val FOCUSED = 0
        const val UNFOCUSED = 1
        const val MINIMIZED = 2
        const val RESTORED = 3
        const val APPEARANCE = 4

        @JvmStatic external fun nativeCreate(activity: Activity)
        @JvmStatic external fun nativeAccessibilityView(view: View)
        @JvmStatic external fun nativeDestroy(finishing: Boolean)
        @JvmStatic external fun nativeLifecycle(state: Int)
        @JvmStatic external fun nativeTrimMemory(level: Int)
        @JvmStatic external fun nativeSurfaceChanged(surface: Surface, width: Int, height: Int, density: Float)
        @JvmStatic external fun nativeSurfaceDestroyed()
        @JvmStatic external fun nativePointer(
            phase: Int,
            id: Int,
            tool: Int,
            x: Float,
            y: Float,
            pressure: Float,
            tilt: Float,
            orientation: Float,
            barrel: Boolean,
            age: Double,
        )
        @JvmStatic external fun nativePenTap()
        @JvmStatic external fun nativeDropped(paths: Array<String>, x: Float, y: Float)
        @JvmStatic external fun nativePad(id: Int, name: String?, buttons: Int, axes: FloatArray?)
        @JvmStatic external fun nativeMouse(action: Int, x: Float, y: Float, button: Int, held: Int, meta: Int)
        @JvmStatic external fun nativeWheel(h: Float, v: Float, x: Float, y: Float, meta: Int)
        @JvmStatic external fun nativeInsets(left: Float, top: Float, right: Float, bottom: Float)
        @JvmStatic external fun nativeScreenShape(values: FloatArray)
        @JvmStatic external fun nativeBack(): Boolean
        @JvmStatic external fun nativeHardKeyboard(connected: Boolean)
        @JvmStatic external fun nativeDeviceChanged()
        @JvmStatic external fun nativeOpened(path: String)
        @JvmStatic external fun nativeKeyboard(bottom: Float)
        @JvmStatic external fun nativeLightTheme(): Boolean
        @JvmStatic external fun nativeFrame(): Boolean
        @JvmStatic external fun nativeKey(code: Int, pressed: Boolean, meta: Int)
        @JvmStatic external fun nativeText(text: String)
        @JvmStatic external fun nativePreedit(text: String, cursor: Int)
        @JvmStatic external fun nativeAlertDone(id: Long, answer: Int)
    }
}
