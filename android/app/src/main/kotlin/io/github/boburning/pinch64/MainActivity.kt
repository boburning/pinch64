// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.boburning.pinch64

import android.graphics.Bitmap
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Rect
import android.net.Uri
import android.os.Bundle
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.SurfaceHolder
import android.view.SurfaceView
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
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File
import java.io.IOException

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
            if (uri != null) lifecycleScope.launch { open(uri) }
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
            button("Open") { openDocument.launch(arrayOf("*/*")) }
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
        })
        surface.requestFocus()

        lifecycleScope.launch {
            repeatOnLifecycle(Lifecycle.State.STARTED) {
                launch { viewModel.runFields(input) }
                viewModel.screen.collect { screen ->
                    status.text = screen.status
                    screen.frame?.let(::draw)
                }
            }
        }
    }

    /** Reads the chosen document through the content resolver; it need not be a file. */
    private suspend fun open(uri: Uri) {
        val read = withContext(Dispatchers.IO) {
            runCatching {
                val stream = contentResolver.openInputStream(uri)
                    ?: throw IOException("the document cannot be opened")
                stream.use { readBounded(it, MAX_PROGRAM_BYTES) }
            }
        }
        read.fold(
            onSuccess = { program ->
                if (program != null) {
                    viewModel.open(program)
                } else {
                    status.text = "The program is larger than ${MAX_PROGRAM_BYTES / 1024} KiB"
                }
            },
            onFailure = { status.text = "The program was not read: ${it.message}" },
        )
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

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        val down = when (event.action) {
            KeyEvent.ACTION_DOWN -> true
            KeyEvent.ACTION_UP -> false
            else -> return super.dispatchKeyEvent(event)
        }
        return input.key(event.keyCode, down) || super.dispatchKeyEvent(event)
    }

    override fun onGenericMotionEvent(event: MotionEvent): Boolean {
        if (event.isFromSource(InputDevice.SOURCE_JOYSTICK) && event.action == MotionEvent.ACTION_MOVE) {
            input.axes(
                event.getAxisValue(MotionEvent.AXIS_X),
                event.getAxisValue(MotionEvent.AXIS_Y),
                event.getAxisValue(MotionEvent.AXIS_Z),
                event.getAxisValue(MotionEvent.AXIS_RZ),
            )
            return true
        }
        return super.onGenericMotionEvent(event)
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
