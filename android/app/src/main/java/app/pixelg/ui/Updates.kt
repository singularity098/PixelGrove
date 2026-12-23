package app.pixelg.ui

import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import app.pixelg.BuildConfig
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL
import kotlin.concurrent.thread

/**
 * The update check: at most once a day, in the background, it reads build.json of the chosen
 * channel's latest GitHub release and compares build numbers. It only shows a notice that opens the
 * release page: nothing is downloaded or installed, and nothing about the user is sent.
 */
object UpdateCheck {
    private const val REPO = "https://github.com/singularity098/pixelgrove/releases"
    private const val DAY = 24L * 60 * 60 * 1000

    data class State(val check: Boolean = false, val dev: Boolean = false, val notice: String = "")

    var state by mutableStateOf(State())
        private set

    private fun prefs(context: Context) = context.applicationContext.getSharedPreferences("updates", Context.MODE_PRIVATE)

    // On by default, except in local builds; the channel follows the build's own until picked.
    private fun enabled(context: Context) = prefs(context).getBoolean("check", BuildConfig.BUILD_NUMBER > 0)
    private fun channel(context: Context) =
        prefs(context).getString("channel", null) ?: if (BuildConfig.CHANNEL == "dev") "dev" else "release"

    fun refresh(context: Context) {
        val p = prefs(context)
        val c = channel(context)
        val build = p.getInt("latest_build_$c", 0)
        val version = p.getString("latest_version_$c", "") ?: ""
        val newer = build > 0 &&
            if (BuildConfig.BUILD_NUMBER > 0) build > BuildConfig.BUILD_NUMBER else higher(version, BuildConfig.APP_VERSION)
        val notice = if (enabled(context) && newer && build != p.getInt("dismissed", 0)) "PixelG $version build $build is out" else ""
        state = State(enabled(context), c == "dev", notice)
    }

    private fun higher(a: String, b: String): Boolean {
        val x = a.split('.').map { it.toIntOrNull() ?: 0 }
        val y = b.split('.').map { it.toIntOrNull() ?: 0 }
        for (i in 0 until 3) {
            val d = x.getOrElse(i) { 0 } - y.getOrElse(i) { 0 }
            if (d != 0) return d > 0
        }
        return false
    }

    fun checkIfDue(context: Context) {
        val app = context.applicationContext
        refresh(app)
        if (!enabled(app)) return
        val p = prefs(app)
        val c = channel(app)
        val now = System.currentTimeMillis()
        if (now - p.getLong("checked_$c", 0) in 0 until DAY) return
        p.edit().putLong("checked_$c", now).apply() // a failed try waits a day too
        thread {
            try {
                val url = REPO + if (c == "dev") "/download/dev/build.json" else "/latest/download/build.json"
                val connection = URL(url).openConnection() as HttpURLConnection
                connection.connectTimeout = 10_000
                connection.readTimeout = 10_000
                connection.setRequestProperty("User-Agent", "PixelG")
                try {
                    if (connection.responseCode != 200) return@thread
                    val json = JSONObject(connection.inputStream.bufferedReader().use { it.readText().take(4096) })
                    val version = json.getString("version")
                    if (!Regex("[0-9.]{1,32}").matches(version)) return@thread
                    p.edit().putString("latest_version_$c", version).putInt("latest_build_$c", json.getInt("build")).apply()
                    refresh(app)
                } finally {
                    connection.disconnect()
                }
            } catch (_: Exception) {
                // Offline, or no release yet: say nothing.
            }
        }
    }

    fun setEnabled(context: Context, on: Boolean) {
        prefs(context).edit().putBoolean("check", on).apply()
        checkIfDue(context)
    }

    fun setDev(context: Context, dev: Boolean) {
        prefs(context).edit().putString("channel", if (dev) "dev" else "release").apply()
        checkIfDue(context)
    }

    fun dismiss(context: Context) {
        val p = prefs(context)
        p.edit().putInt("dismissed", p.getInt("latest_build_${channel(context)}", 0)).apply()
        refresh(context)
    }

    fun openPage(context: Context) {
        val page = REPO + if (channel(context) == "dev") "/tag/dev" else "/latest"
        try {
            context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(page)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        } catch (_: Exception) {
        }
    }
}

/** The small "a newer build is out" bar above the navigation. */
@Composable
fun UpdateNotice() {
    val context = LocalContext.current
    val notice = UpdateCheck.state.notice
    if (notice.isEmpty()) return
    Surface(color = MaterialTheme.colorScheme.surfaceContainerHigh) {
        Row(
            Modifier.fillMaxWidth().navigationBarsPadding().padding(start = 16.dp, end = 8.dp),
            horizontalArrangement = Arrangement.spacedBy(4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(notice, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
            TextButton(onClick = { UpdateCheck.openPage(context) }) { Text("Open") }
            TextButton(onClick = { UpdateCheck.dismiss(context) }) { Text("Dismiss") }
        }
    }
}
