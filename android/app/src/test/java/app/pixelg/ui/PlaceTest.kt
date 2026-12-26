package app.pixelg.ui

import android.graphics.Bitmap
import android.graphics.Color
import android.os.Environment
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.hasContentDescription
import androidx.compose.ui.test.hasScrollToIndexAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.longClick
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.swipeUp
import androidx.test.core.app.ApplicationProvider
import app.pixelg.core.Engine
import app.pixelg.core.Library
import app.pixelg.ui.theme.PixelGTheme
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
import java.time.LocalDate
import java.time.ZoneOffset

/**
 * Finding your place again in long lists, over a real library of 400 photos, one a day:
 * back from the viewer, and with every page of the list still to come.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = "w411dp-h891dp-xxhdpi")
class PlaceTest {
    @get:Rule
    val compose = createComposeRule()

    private val newest = LocalDate.parse("2025-01-01")

    private fun library(count: Int) {
        val dcim = File(Environment.getExternalStorageDirectory(), "DCIM/Camera").apply { mkdirs() }
        val picture = Bitmap.createBitmap(32, 32, Bitmap.Config.ARGB_8888).apply { eraseColor(Color.BLUE) }
        for (i in 0 until count) {
            File(dcim, "P%04d.jpg".format(i)).apply {
                outputStream().use { picture.compress(Bitmap.CompressFormat.JPEG, 80, it) }
                setLastModified(newest.minusDays(i.toLong()).atTime(12, 0).toInstant(ZoneOffset.UTC).toEpochMilli())
            }
        }
        runBlocking {
            Engine.start(ApplicationProvider.getApplicationContext())
            check(Engine.started) { Engine.error ?: "not started" }
            repeat(600) {
                val status = Library.status()
                if (status.images >= count && !status.scanning) return@runBlocking
                Thread.sleep(50)
            }
            error("the library wasn't indexed in time")
        }
    }

    private fun settle(ms: Long = 1500) {
        repeat((ms / 100).toInt()) {
            Thread.sleep(100)
            compose.mainClock.advanceTimeBy(100)
        }
        compose.waitForIdle()
    }

    /** The numbers of the photos on screen, in order. */
    private fun shown(): List<Int> {
        val name = Regex("P(\\d{4})\\.jpg")
        val tile = SemanticsMatcher("photo") { node ->
            node.config.getOrNull(SemanticsProperties.ContentDescription)?.any { name.matches(it) } == true
        }
        return compose.onAllNodes(tile).fetchSemanticsNodes()
            .filter { it.boundsInRoot.height > 1 }
            .map { name.matchEntire(it.config[SemanticsProperties.ContentDescription].first())!!.groupValues[1].toInt() }
            .sorted()
    }

    private fun swipeUp(times: Int) = repeat(times) {
        compose.onAllNodes(hasScrollToIndexAction())[0].performTouchInput {
            swipeUp(startY = height * 0.9f, endY = height * 0.1f, durationMillis = 400)
        }
        settle(300)
    }

    private fun tap(description: String, wait: Long = 1500) {
        compose.onAllNodes(hasContentDescription(description))[0].performClick()
        settle(wait)
    }

    private fun goTo(page: String) {
        tap("Menu", 800)
        compose.onAllNodes(hasText(page))[0].performClick()
        settle(2000)
    }

    /** Opens a photo in the middle of the screen and closes it again. */
    private fun openAndClose() {
        val shown = shown()
        tap("P%04d.jpg".format(shown[shown.size / 2]))
        assertTrue("the viewer is open", compose.onAllNodes(hasContentDescription("Info")).fetchSemanticsNodes().isNotEmpty())
        tap("Back", 2000)
    }

    @Test
    fun long_lists_keep_their_place() {
        library(400)
        compose.setContent { PixelGTheme { PixelGApp() } }
        settle(2000)

        // The Timeline: the bar names the month of the first photo shown, not of the one
        // as many photos down as there are photos and day headers above it.
        goTo("Timeline")
        for (round in 1..3) {
            swipeUp(3)
            settle(600)
            val month = formatMonth(newest.minusDays(shown().first().toLong()).atTime(12, 0).toEpochSecond(ZoneOffset.UTC))
            assertTrue("$month is in the bar", compose.onAllNodes(hasText(month)).fetchSemanticsNodes().isNotEmpty())
        }
        var before = shown()
        assertTrue("scrolled down: $before", before.first() > 10)
        openAndClose()
        assertEquals(before, shown())

        // A folder, past its first page of 150: still there, and it goes on to its end.
        goTo("Photos")
        compose.onAllNodes(hasText("Camera"))[0].performClick()
        settle(1500)
        swipeUp(9)
        settle(800)
        before = shown()
        assertTrue("past the first page: $before", before.first() > 150)
        openAndClose()
        assertEquals(before, shown())
        swipeUp(14)
        settle(1000)
        assertEquals(399, shown().last())

        // Explore's groups can be picked from like every other list.
        tap("Back")
        goTo("Explore")
        compose.onAllNodes(hasText("2024"))[0].performClick()
        settle(1500)
        compose.onAllNodes(hasContentDescription("P0001.jpg"))[0].performTouchInput { longClick() }
        settle(800)
        tap("P0002.jpg", 500)
        assertTrue("two picked", compose.onAllNodes(hasContentDescription("Selected")).fetchSemanticsNodes().size == 2)
        tap("Cancel selection", 500)
    }
}
