package app.pixelg.ui.components

import app.pixelg.core.Engine
import app.pixelg.core.MediaItem
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** Lists loaded page by page while the library changes under them. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class PagedMediaTest {
    private fun photo(id: Long) = MediaItem(id = id, name = "$id.jpg", kind = "image", takenAt = id)

    /** A library of `count` photos, newest first, served as the engine does (500 at most). */
    private class Shelf(var ids: List<Long>) {
        var asked = 0
    }

    private fun list(shelf: Shelf) = PagedMedia(pageSize = 150) { _, offset, limit ->
        shelf.asked++
        val page = shelf.ids.drop(offset).take(limit.coerceAtMost(500)).map(::photo)
        PageResult(page, shelf.ids.size, offset + page.size < shelf.ids.size)
    }

    @Test
    fun photos_that_arrive_while_scrolling_show_once() = runBlocking {
        val shelf = Shelf((1000L downTo 1).toList())
        val list = list(shelf)
        list.loadMore()
        shelf.ids = (1010L downTo 1).toList() // ten new ones push the rest down
        list.loadMore()
        assertEquals(list.items.size, list.items.map { it.id }.toSet().size)
        list.reload()
        assertEquals(1010L, list.items.first().id)
        assertEquals(list.items.size, list.items.map { it.id }.toSet().size)
    }

    @Test
    fun loading_again_keeps_as_many() = runBlocking {
        val shelf = Shelf((2000L downTo 1).toList())
        val list = list(shelf)
        repeat(6) { list.loadMore() }
        assertEquals(900, list.items.size)
        list.reload()
        assertEquals(900, list.items.size)
        assertTrue(list.more)
        shelf.ids = (700L downTo 1).toList()
        list.reload()
        assertEquals(700, list.items.size)
        assertFalse(list.more)
    }

    @Test
    fun catching_up_loads_only_after_a_change() = runBlocking {
        val shelf = Shelf((10L downTo 1).toList())
        val list = list(shelf)
        list.catchUp()
        assertEquals("nothing to catch up with yet", 0, shelf.asked)
        list.loadMore()
        list.catchUp()
        assertEquals(1, shelf.asked)
        shelf.ids = (11L downTo 1).toList()
        Engine.changed()
        list.catchUp()
        assertEquals(2, shelf.asked)
        assertEquals(11, list.items.size)
        list.catchUp()
        assertEquals(2, shelf.asked)
    }
}
