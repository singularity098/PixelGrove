package app.pixelg.thumbs

import android.graphics.Bitmap
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.withTransform
import kotlin.math.max
import kotlin.math.min

/**
 * A full-size photo cut into tiles. Android refuses to draw a bitmap over about 100 MB
 * (25 megapixels; it crashes the app), and graphics chips limit how wide one may be.
 *
 * Halved copies come along, down to [SMALLEST]: drawing 32 megapixels onto a screen with
 * a fraction of that skips pixels, which looks jagged, so the closest copy is drawn.
 */
class TiledImage private constructor(private val levels: List<Level>) {
    private class Tile(val x: Int, val y: Int, val image: ImageBitmap)
    private class Level(val width: Int, val height: Int, val tiles: List<Tile>)

    val width get() = levels[0].width
    val height get() = levels[0].height
    val bytes: Long = levels.sumOf { it.width.toLong() * it.height * 4 }

    /** Draws the photo centred, as large as fits. `zoom`: how much it's enlarged after that. */
    fun DrawScope.drawFit(zoom: Float) {
        val fit = min(size.width / width, size.height / height)
        val level = levels.last { it === levels[0] || it.width >= width * fit * zoom }
        val scale = fit * width / level.width
        withTransform({
            translate((size.width - width * fit) / 2, (size.height - height * fit) / 2)
            scale(scale, fit * height / level.height, Offset.Zero)
        }) {
            level.tiles.forEach { drawImage(it.image, Offset(it.x.toFloat(), it.y.toFloat())) }
        }
    }

    companion object {
        private const val TILE = 2048
        private const val SMALLEST = 4096

        /** Cuts up `source` (a software bitmap), which is recycled. */
        fun of(source: Bitmap): TiledImage {
            val levels = mutableListOf<Level>()
            var bitmap = source
            while (true) {
                levels += cut(bitmap)
                if (max(bitmap.width, bitmap.height) <= SMALLEST) break
                val half = Bitmap.createScaledBitmap(bitmap, max(1, bitmap.width / 2), max(1, bitmap.height / 2), true)
                bitmap.recycle()
                bitmap = half
            }
            bitmap.recycle()
            return TiledImage(levels)
        }

        private fun cut(bitmap: Bitmap): Level {
            val tiles = mutableListOf<Tile>()
            for (y in 0 until bitmap.height step TILE) for (x in 0 until bitmap.width step TILE) {
                val part = Bitmap.createBitmap(bitmap, x, y, min(TILE, bitmap.width - x), min(TILE, bitmap.height - y))
                // In graphics memory, or every frame would upload them again.
                val tile = checkNotNull(part.copy(Bitmap.Config.HARDWARE, false)) { "no graphics memory" }
                if (part !== bitmap) part.recycle() // the whole picture may be one tile
                tiles += Tile(x, y, tile.asImageBitmap())
            }
            return Level(bitmap.width, bitmap.height, tiles)
        }
    }
}
