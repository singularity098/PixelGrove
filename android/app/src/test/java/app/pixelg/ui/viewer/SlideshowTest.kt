package app.pixelg.ui.viewer

import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.navigation.compose.NavHost
import androidx.navigation.compose.composable
import androidx.navigation.compose.rememberNavController
import app.pixelg.core.MediaItem
import app.pixelg.core.Prefs
import app.pixelg.ui.LocalNav
import app.pixelg.ui.components.PageResult
import app.pixelg.ui.components.PagedMedia
import app.pixelg.ui.theme.PixelGTheme
import kotlinx.coroutines.runBlocking
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlin.concurrent.thread

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = "w411dp-h891dp-xxhdpi")
class SlideshowTest {
    @get:Rule
    val compose = createComposeRule()

    /**
     * Going round looking for a photo that isn't there froze the app. Nothing can interrupt
     * that (JUnit's timeout waits for it too), so if it's back, end the process.
     */
    @Test
    fun only_videos_with_videos_off() {
        val finished = CountDownLatch(1)
        thread(isDaemon = true) {
            if (!finished.await(60, TimeUnit.SECONDS)) {
                System.err.println("The slideshow hangs when there's nothing to show.")
                Runtime.getRuntime().halt(1)
            }
        }
        Prefs.setSlideVideos(false)
        Prefs.setSlideShuffle(false)
        val videos = (1L..3).map { MediaItem(id = it, name = "$it.mp4", kind = "video", takenAt = it) }
        val list = PagedMedia { _, _, _ -> PageResult(videos, videos.size, false) }
        runBlocking { list.loadMore() }
        compose.setContent {
            PixelGTheme {
                val nav = rememberNavController()
                CompositionLocalProvider(LocalNav provides nav) {
                    NavHost(nav, "start") {
                        composable("start") { LaunchedEffect(Unit) { ViewerSession.slideshow(nav, list, 0) } }
                        composable("slideshow") { SlideshowScreen() }
                    }
                }
            }
        }
        repeat(20) {
            Thread.sleep(50)
            compose.mainClock.advanceTimeBy(100)
        }
        compose.waitForIdle()
        compose.onNode(hasText("Nothing to show (videos are switched off).")).assertIsDisplayed()
        finished.countDown()
    }
}
