package app.pixelg.ui.viewer

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.os.Environment
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.toPixelMap
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onRoot
import androidx.test.core.app.ApplicationProvider
import app.pixelg.core.Engine
import app.pixelg.core.Library
import app.pixelg.thumbs.Thumbnails
import app.pixelg.thumbs.TiledImage
import com.github.takahirom.roborazzi.captureRoboImage
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.io.File
import kotlin.math.abs

/** Zooming in shows every pixel, JPEG XL (which Android can't decode) included. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = "w400dp-h400dp-mdpi")
class FullSizeTest {
    @get:Rule
    val compose = createComposeRule()

    @Test
    fun jpegXlIsLoadedAtFullSize() {
        val dcim = File(Environment.getExternalStorageDirectory(), "DCIM/Camera").apply { mkdirs() }
        // 3000×1500; its viewer preview is 2048×1024.
        File("../../tests/fixtures/wide.jxl").copyTo(File(dcim, "wide.jxl"))
        val image = runBlocking {
            Engine.start(ApplicationProvider.getApplicationContext())
            check(Engine.started) { Engine.error ?: "not started" }
            repeat(400) {
                val status = Library.status()
                if (status.images < 1 || status.scanning) Thread.sleep(50)
            }
            val item = Library.folderMedia(Library.albums("newest", 0, 1).items.first().id, 0, 1).items.single()
            checkNotNull(Thumbnails.original(item.id, item.trash, item.v)).also {
                assertTrue("kept for stepping back", Thumbnails.cachedOriginal(item.id, item.trash, item.v) === it)
            }
        }
        assertEquals(3000 to 1500, image.width to image.height)
    }

    /** Tiles and the halved copy land where the whole picture would. */
    @Test
    fun tilesDrawAsOnePicture() {
        fun red(x: Int) = x * 255 / 4999
        val source = Bitmap.createBitmap(5000, 5000, Bitmap.Config.ARGB_8888)
        val row = IntArray(5000)
        for (y in 0 until 5000) {
            for (x in 0 until 5000) row[x] = (0xFF shl 24) or (red(x) shl 16) or (red(y) shl 8)
            source.setPixels(row, 0, 5000, 0, y, 5000, 1)
        }
        val image = TiledImage.of(source)
        // Zoomed in, the full-size tiles are drawn instead of the halved copy.
        var zoom by mutableFloatStateOf(1f)
        compose.setContent { Canvas(Modifier.fillMaxSize()) { with(image) { drawFit(zoom) } } }
        for (z in listOf(1f, 8f)) {
            zoom = z
            compose.waitForIdle()
            val shot = File("build/outputs/roborazzi/tiles-$z.png")
            compose.onRoot().captureRoboImage(shot.path)
            val pixels = BitmapFactory.decodeFile(shot.path).asImageBitmap().toPixelMap()
            assertEquals(400 to 400, pixels.width to pixels.height)
            for (x in 5 until pixels.width step 13) for (y in 5 until pixels.height step 13) {
                val c = pixels[x, y]
                val near = abs(c.red - x / 400f) < 0.03f && abs(c.green - y / 400f) < 0.03f
                assertTrue("$c at $x,$y, zoom $z", near)
            }
        }
    }
}
