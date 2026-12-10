// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

import android.content.ActivityNotFoundException
import android.graphics.Bitmap
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Rect
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.WindowInsets
import android.widget.Button
import android.widget.LinearLayout
import android.widget.TextView
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.viewModels
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import androidx.lifecycle.viewmodel.initializer
import androidx.lifecycle.viewmodel.viewModelFactory
import kotlinx.coroutines.launch
import java.io.File
import java.io.IOException
import kotlin.math.abs

/**
 * The M1 diagnostic screen. The activity owns the surface and input; the
 * [DiagnosticViewModel] owns the native session. Fields run only while the
 * activity is started.
 */
class MainActivity : ComponentActivity(), SurfaceHolder.Callback {
    private val viewModel: DiagnosticViewModel by viewModels { factory(filesDir) }
    private val input = ControllerInput()
    private lateinit var surface: SurfaceView
    private lateinit var status: TextView
    private var surfaceReady = false
    private var bitmap: Bitmap? = null
    private val paint = Paint().apply { isFilterBitmap = false }

    private val openDocument =
        registerForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
            if (uri != null) open(uri)
        }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        surface = SurfaceView(this).apply {
            holder.addCallback(this@MainActivity)
            isFocusable = true
            isFocusableInTouchMode = true
        }
        status = TextView(this)
        val buttons = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            fun button(label: String, action: () -> Unit) =
                addView(Button(this@MainActivity).apply {
                    text = label
                    isFocusable = false
                    setOnClickListener { action() }
                })
            button("Open") {
                // Some devices have no activity for ACTION_OPEN_DOCUMENT (an
                // Android Automated Test Device image, for one).
                try {
                    openDocument.launch(arrayOf("*/*"))
                } catch (e: ActivityNotFoundException) {
                    viewModel.noDocumentPicker()
                }
            }
            button("Reset") { viewModel.reset() }
            button("Save state") { viewModel.saveState() }
            button("Load state") { viewModel.loadState() }
        }
        setContentView(LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(Color.BLACK)
            addView(buttons)
            addView(status)
            addView(surface, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, 0, 1f))
            // Apps targeting API 35+ are drawn edge to edge: keep the controls
            // clear of the system bars and display cutout.
            setOnApplyWindowInsetsListener { view, insets ->
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                    val bars = insets.getInsets(
                        WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout(),
                    )
                    view.setPadding(bars.left, bars.top, bars.right, bars.bottom)
                } else {
                    @Suppress("DEPRECATION")
                    view.setPadding(
                        insets.systemWindowInsetLeft,
                        insets.systemWindowInsetTop,
                        insets.systemWindowInsetRight,
                        insets.systemWindowInsetBottom,
                    )
                }
                insets
            }
        })
        surface.requestFocus()

        lifecycleScope.launch {
            repeatOnLifecycle(Lifecycle.State.STARTED) {
                launch { viewModel.runFields(input) }
                viewModel.screen.collect { screen ->
                    status.text = screen.status.text
                    screen.frame?.let(::draw)
                }
            }
        }
    }

    /** Reads the chosen document through the content resolver; it need not be a file. */
    private fun open(uri: Uri) {
        val resolver = applicationContext.contentResolver
        viewModel.openDocument {
            val stream = resolver.openInputStream(uri)
                ?: throw IOException("the document cannot be opened")
            stream.use { readBounded(it, MAX_PROGRAM_BYTES) }
        }
    }

    private fun draw(frame: Frame) {
        if (!surfaceReady) return
        val image = bitmap?.takeIf { it.width == frame.width && it.height == frame.height }
            ?: Bitmap.createBitmap(frame.width, frame.height, Bitmap.Config.ARGB_8888).also { bitmap = it }
        image.setPixels(frame.pixels, 0, frame.width, 0, 0, frame.width, frame.height)
        val canvas = surface.holder.lockCanvas() ?: return
        try {
            canvas.drawColor(Color.BLACK)
            // Letterboxed 4:3, nearest sampling, as the desktop adapter presents it.
            val scale = minOf(canvas.width / 4f, canvas.height / 3f)
            val width = (scale * 4).toInt()
            val height = (scale * 3).toInt()
            val left = (canvas.width - width) / 2
            val top = (canvas.height - height) / 2
            canvas.drawBitmap(image, null, Rect(left, top, left + width, top + height), paint)
        } finally {
            surface.holder.unlockCanvasAndPost(canvas)
        }
    }

    override fun surfaceCreated(holder: SurfaceHolder) {
        surfaceReady = true
    }

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
        viewModel.screen.value.frame?.let(::draw)
    }

    override fun surfaceDestroyed(holder: SurfaceHolder) {
        surfaceReady = false
    }

    // Keys reach these through Activity.dispatchKeyEvent, after the focused
    // SurfaceView declines them and before focus navigation or fallback keys
    // (BUTTON_B as BACK). The SurfaceView declines ENTER and DPAD_CENTER only
    // because it is not clickable: a click listener on it would take them.
    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean =
        input.key(keyCode, true) || super.onKeyDown(keyCode, event)

    override fun onKeyUp(keyCode: Int, event: KeyEvent): Boolean =
        input.key(keyCode, false) || super.onKeyUp(keyCode, event)

    override fun onGenericMotionEvent(event: MotionEvent): Boolean {
        if (event.isFromSource(InputDevice.SOURCE_JOYSTICK) && event.action == MotionEvent.ACTION_MOVE) {
            input.axes(
                centered(event, MotionEvent.AXIS_X),
                centered(event, MotionEvent.AXIS_Y),
                centered(event, MotionEvent.AXIS_Z),
                centered(event, MotionEvent.AXIS_RZ),
                hatX = event.getAxisValue(MotionEvent.AXIS_HAT_X),
                hatY = event.getAxisValue(MotionEvent.AXIS_HAT_Y),
                trigger = maxOf(
                    event.getAxisValue(MotionEvent.AXIS_LTRIGGER),
                    event.getAxisValue(MotionEvent.AXIS_BRAKE),
                ),
            )
            return true
        }
        return super.onGenericMotionEvent(event)
    }

    /** A stick axis, with the device's flat (dead) zone read as centred. */
    private fun centered(event: MotionEvent, axis: Int): Float {
        val value = event.getAxisValue(axis)
        val flat = event.device?.getMotionRange(axis, event.source)?.flat ?: 0f
        return if (abs(value) > flat) value else 0f
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        // Releases of keys held when focus left (to the document picker, for
        // example) are delivered elsewhere.
        if (!hasFocus) input.clear()
    }

    private companion object {
        fun factory(filesDir: File): ViewModelProvider.Factory {
            Native.loadLibrary()
            return viewModelFactory {
                initializer {
                    DiagnosticViewModel(
                        loader = NativeSession,
                        store = AppStateStore(File(filesDir, "m1.state")),
                        fieldPeriodNanos = (1e9 / Native.fieldRate()).toLong(),
                    )
                }
            }
        }
    }
}
