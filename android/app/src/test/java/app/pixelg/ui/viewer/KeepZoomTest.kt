package app.pixelg.ui.viewer

import android.os.Environment
import android.os.Looper
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.layout.boundsInRoot
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.navigation.compose.NavHost
import androidx.navigation.compose.composable
import androidx.navigation.compose.rememberNavController
import androidx.test.core.app.ApplicationProvider
import app.pixelg.core.Engine
import app.pixelg.core.Library
import app.pixelg.thumbs.Thumbnails
import app.pixelg.ui.LocalNav
import app.pixelg.ui.components.PageResult
import app.pixelg.ui.components.PagedMedia
import app.pixelg.ui.theme.PixelGTheme
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.io.File
import java.time.Duration

/**
 * Stepping with "keep zoom" never draws a frame at normal size. A real activity instead of
 * a Compose test rule: the rule runs effects before a frame can be looked at, which hides
 * exactly the one-frame flash this is about.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = "w411dp-h891dp-xxhdpi")
class KeepZoomTest {
    private lateinit var root: View

    private fun pass(ms: Long) = shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(ms))

    /** Lets time pass with pauses, for previews loading on background threads. */
    private fun settle() = repeat(10) {
        Thread.sleep(50)
        pass(100)
    }

    private fun nodes(): List<SemanticsNode> {
        fun walk(n: SemanticsNode): List<SemanticsNode> = listOf(n) + n.children.flatMap(::walk)
        return walk((root as RootForTest).semanticsOwner.unmergedRootSemanticsNode)
    }

    private fun SemanticsNode.isCalled(name: String) =
        config.getOrNull(SemanticsProperties.ContentDescription)?.contains(name) == true

    private fun findRoot(v: View): View? =
        if (v is RootForTest) v else (v as? ViewGroup)?.let { g -> (0 until g.childCount).firstNotNullOfOrNull { findRoot(g.getChildAt(it)) } }

    private fun touch(action: Int, x: Float, y: Float) {
        val now = android.os.SystemClock.uptimeMillis()
        val event = MotionEvent.obtain(now, now, action, x, y, 0)
        root.dispatchTouchEvent(event)
        event.recycle()
    }

    @Test
    fun steppingDoesNotFlash() {
        val dcim = File(Environment.getExternalStorageDirectory(), "DCIM/Camera").apply { mkdirs() }
        listOf("red", "green", "blue").forEachIndexed { i, name ->
            javaClass.getResourceAsStream("/$name.jpg")!!.use { input ->
                File(dcim, "IMG_$i.jpg").outputStream().use { input.copyTo(it) }
            }
        }
        val items = runBlocking {
            Engine.start(ApplicationProvider.getApplicationContext())
            check(Engine.started) { Engine.error ?: "not started" }
            repeat(400) {
                val status = Library.status()
                if (status.images < 3 || status.scanning) Thread.sleep(50)
            }
            Library.folderMedia(Library.albums("newest", 0, 1).items.first().id, 0, 3).items
        }
        assertEquals(3, items.size)
        // As if they came from the grid: the viewer starts with its thumbnails.
        runBlocking { items.forEach { checkNotNull(Thumbnails.load(it.id, it.kind, Thumbnails.THUMB, it.trash, it.v)) } }
        val list = PagedMedia { _, _, _ -> PageResult(items, items.size, false) }

        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup().get()
        activity.setContent {
            PixelGTheme {
                val nav = rememberNavController()
                CompositionLocalProvider(LocalNav provides nav) {
                    NavHost(nav, "start") {
                        composable("start") {
                            LaunchedEffect(Unit) {
                                list.loadMore()
                                ViewerSession.open(nav, list, 0)
                            }
                        }
                        composable("viewer") { ViewerScreen() }
                    }
                }
            }
        }
        settle()
        root = findRoot(activity.window.decorView)!!
        settle()

        /** The photos on screen, each with how wide it is drawn relative to the screen. */
        fun shown() = items.flatMap { item ->
            nodes().filter { it.isCalled(item.name) }.mapNotNull { n ->
                val c = n.layoutInfo.coordinates
                if (!c.isAttached || c.boundsInRoot().width < 1f) return@mapNotNull null
                val left = n.layoutInfo.coordinates.localToRoot(Offset.Zero).x
                val right = c.localToRoot(Offset(c.size.width.toFloat(), 0f)).x
                item.name to Math.round((right - left) / root.width * 10) / 10f
            }
        }
        assertEquals(listOf(items[0].name to 1f), shown())
        repeat(2) {
            touch(MotionEvent.ACTION_DOWN, 500f, 1000f)
            pass(20)
            touch(MotionEvent.ACTION_UP, 500f, 1000f)
            pass(80)
        }
        settle()
        assertEquals(listOf(items[0].name to 2.5f), shown())

        val drawn = mutableListOf<List<Pair<String, Float>>>()
        root.viewTreeObserver.addOnPreDrawListener {
            // Compose lays out as part of drawing, which comes right after this.
            (root as RootForTest).measureAndLayoutForTest()
            drawn += shown()
            true
        }
        for ((button, from, to) in listOf(Triple("Next", 0, 1), Triple("Next", 1, 2), Triple("Previous", 2, 1), Triple("Previous", 1, 0))) {
            drawn.clear()
            val icon = nodes().first { it.isCalled("$button, keeping the zoom") }
            generateSequence(icon) { it.parent }.firstNotNullOf { it.config.getOrNull(SemanticsActions.OnClick) }.action!!()
            settle()
            val before = listOf(items[from].name to 2.5f)
            val after = listOf(items[to].name to 2.5f)
            assertTrue("$button: $drawn", drawn.isNotEmpty() && drawn.last() == after)
            assertEquals("$button: $drawn", emptyList<Any>(), drawn.filter { it != before && it != after })
        }
    }
}
