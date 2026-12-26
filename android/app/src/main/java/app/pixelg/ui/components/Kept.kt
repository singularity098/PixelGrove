package app.pixelg.ui.components

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewmodel.compose.viewModel

/** What a page keeps while another one (the viewer, a folder) covers it. */
class Kept : ViewModel() {
    private val values = HashMap<String, Pair<Any?, Any>>()

    @Suppress("UNCHECKED_CAST")
    fun <T : Any> get(name: String, key: Any?, create: () -> T): T {
        values[name]?.let { (madeFor, value) -> if (madeFor == key) return value as T }
        return create().also { values[name] = key to it }
    }
}

/**
 * Like `remember(key)`, but kept while the page is covered by another: going to the viewer
 * takes a page out of the composition, and `remember` with it. A list loaded again from its
 * first page would then lose the place it was scrolled to. `name` tells a page's kept
 * things apart.
 */
@Composable
fun <T : Any> rememberKept(name: String, key: Any? = null, create: () -> T): T {
    val kept = viewModel { Kept() }
    return remember(kept, name, key) { kept.get(name, key, create) }
}
