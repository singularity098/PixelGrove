package app.pixelg.ui.viewer

import android.app.Activity
import android.content.pm.ActivityInfo
import android.graphics.ImageDecoder
import android.graphics.drawable.AnimatedImageDrawable
import android.graphics.drawable.Drawable
import android.net.Uri
import android.widget.ImageView
import androidx.annotation.OptIn
import androidx.compose.animation.core.animate
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculateCentroid
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChanged
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.viewinterop.AndroidView
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.VideoSize
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.ui.PlayerView
import app.pixelg.core.Native
import app.pixelg.thumbs.Thumbnails
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File
import kotlin.math.max
import kotlin.math.min

private const val MAX_SCALE = 8f

/** A photo's zoom: its scale, and how far it is panned from the centre (in pixels). */
data class Zoom(val scale: Float, val offset: Offset) {
    companion object {
        val None = Zoom(1f, Offset.Zero)
    }
}

/**
 * Carries the zoom from one photo to the next for the viewer's "keep zoom" buttons: the
 * page on screen reports its zoom into `now`, and the page stepped to takes `next`.
 */
class ZoomCarry {
    var now = Zoom.None
    private var next by mutableStateOf<Pair<Long, Zoom>?>(null)

    fun carryTo(id: Long) {
        next = id to now
    }

    /** The zoom to start `id` at, once: null to start at normal size. */
    fun take(id: Long): Zoom? {
        val (forId, zoom) = next ?: return null
        next = null
        return zoom.takeIf { forId == id }
    }
}

/**
 * A photo that zooms (pinch, double tap) and pans. It shows the 2048 px preview, and
 * draws the full-resolution original over it once zoomed in. One finger only pans while
 * zoomed, so swiping between photos still works at normal size.
 */
@Composable
fun ZoomableImage(
    item: app.pixelg.core.MediaItem,
    onTap: () -> Unit,
    onZoomed: (Boolean) -> Unit,
    /** A playing animation (GIF, animated WebP) shown in place of the still preview. */
    animation: Drawable? = null,
    /** The page on screen; the others go back to normal size, so steps start unzoomed. */
    current: Boolean = true,
    carry: ZoomCarry? = null,
) {
    val scope = rememberCoroutineScope()
    var scale by remember { mutableFloatStateOf(1f) }
    var offset by remember { mutableStateOf(Offset.Zero) }
    var size by remember { mutableStateOf(IntSize.Zero) }
    val thumb = remember(item.id) { Thumbnails.cached(item.id, Thumbnails.THUMB, item.trash, item.v) }
    val large by produceState<ImageBitmap?>(
        Thumbnails.cached(item.id, Thumbnails.LARGE, item.trash, item.v), item.id, item.v,
    ) {
        // After an edit (a new version) the old picture is still held: start over.
        value = Thumbnails.cached(item.id, Thumbnails.LARGE, item.trash, item.v)
        if (value == null) value = Thumbnails.load(item.id, item.kind, Thumbnails.LARGE, item.trash, item.v)
    }
    // Pages off screen let go of theirs; Thumbnails keeps the last few, for stepping back.
    val wantOriginal = current && scale > 1.6f && animation == null
    var original by remember(item.id, item.v, wantOriginal) {
        mutableStateOf(if (wantOriginal) Thumbnails.cachedOriginal(item.id, item.trash, item.v) else null)
    }
    LaunchedEffect(wantOriginal, item.id, item.v) {
        if (wantOriginal && original == null) original = Thumbnails.original(item.id, item.trash, item.v)
    }

    fun clamp(o: Offset, s: Float): Offset {
        val maxX = size.width * (s - 1) / 2
        val maxY = size.height * (s - 1) / 2
        return Offset(o.x.coerceIn(-maxX, maxX), o.y.coerceIn(-maxY, maxY))
    }

    // While composing, not in an effect: effects run after the page's first frame is drawn,
    // which flashed the photo at normal size before the zoom arrived.
    if (current) {
        carry?.take(item.id)?.let {
            scale = it.scale
            offset = if (size == IntSize.Zero) it.offset else clamp(it.offset, it.scale)
        }
    }
    val zoomed = scale > 1.01f
    LaunchedEffect(zoomed, current) { if (current) onZoomed(zoomed) }
    LaunchedEffect(current) {
        if (!current) {
            scale = 1f
            offset = Offset.Zero
            return@LaunchedEffect
        }
        if (carry != null) snapshotFlow { Zoom(scale, offset) }.collect { carry.now = it }
    }

    fun animateTo(targetScale: Float, focus: Offset) {
        val startScale = scale
        val startOffset = offset
        val center = Offset(size.width / 2f, size.height / 2f)
        val targetOffset = if (targetScale == 1f) Offset.Zero
        else clamp((center - focus) * (targetScale - 1), targetScale)
        scope.launch {
            animate(0f, 1f) { t, _ ->
                scale = startScale + (targetScale - startScale) * t
                offset = startOffset + (targetOffset - startOffset) * t
            }
        }
    }

    Box(
        Modifier
            .fillMaxSize()
            // The pager doesn't clip its pages: a zoomed one would cover its neighbours.
            .clipToBounds()
            .onSizeChanged { size = it }
            .pointerInput(item.id) {
                detectTapGestures(
                    onTap = { onTap() },
                    onDoubleTap = { pos -> animateTo(if (scale > 1.01f) 1f else 2.5f, pos) },
                )
            }
            .pointerInput(item.id) {
                awaitEachGesture {
                    awaitFirstDown(requireUnconsumed = false)
                    do {
                        val event = awaitPointerEvent()
                        val zoom = event.calculateZoom()
                        val pan = event.calculatePan()
                        val multi = event.changes.count { it.pressed } > 1
                        if (multi || scale > 1.01f) {
                            val newScale = (scale * zoom).coerceIn(1f, MAX_SCALE)
                            val centroid = event.calculateCentroid()
                            val center = Offset(size.width / 2f, size.height / 2f)
                            // Keep the point under the fingers in place while zooming.
                            val focus = if (centroid == Offset.Unspecified) center else centroid
                            val zoomed = (offset - (focus - center)) * (newScale / scale) + (focus - center)
                            scale = newScale
                            offset = clamp(zoomed + pan, newScale)
                            event.changes.forEach { if (it.positionChanged()) it.consume() }
                        }
                    } while (event.changes.any { it.pressed })
                }
            },
        contentAlignment = Alignment.Center,
    ) {
        val layer = Modifier.fillMaxSize().graphicsLayer {
            scaleX = scale
            scaleY = scale
            translationX = offset.x
            translationY = offset.y
        }
        if (animation != null) {
            AndroidView(
                factory = { ImageView(it).apply { scaleType = ImageView.ScaleType.FIT_CENTER } },
                update = { it.setImageDrawable(animation) },
                modifier = layer,
            )
        } else {
            (large ?: thumb)?.let { Image(it, contentDescription = item.name, contentScale = ContentScale.Fit, modifier = layer) }
            original?.let { image -> Canvas(layer) { with(image) { drawFit(scale) } } }
        }
    }
}

/** GIFs and WebPs may be animated; Android's decoder tells which really are. */
fun isAnimatable(name: String) = name.substringAfterLast('.', "").lowercase() in setOf("gif", "webp")

/**
 * Decodes an animated GIF or WebP for playing, scaled so its longer side is at most
 * `maxEdge` (or, with `cover`, so its shorter side is about that: grid tiles). Returns
 * null for stills, and for files Android can't decode.
 */
suspend fun loadAnimation(path: String, maxEdge: Int, cover: Boolean = false): AnimatedImageDrawable? =
    withContext(Dispatchers.IO) {
        runCatching {
            ImageDecoder.decodeDrawable(ImageDecoder.createSource(File(path))) { decoder, info, _ ->
                val (w, h) = info.size.width to info.size.height
                val edge = if (cover) min(w, h) else max(w, h)
                val scale = min(1.0, maxEdge.toDouble() / edge)
                if (scale < 1.0) decoder.setTargetSize(max(1, (w * scale).toInt()), max(1, (h * scale).toInt()))
            } as? AnimatedImageDrawable
        }.getOrNull()
    }

/** Plays an animation for as long as it's on screen. */
@Composable
fun rememberAnimation(item: app.pixelg.core.MediaItem, maxEdge: Int, cover: Boolean = false): AnimatedImageDrawable? {
    val animation by produceState<AnimatedImageDrawable?>(null, item.id, item.v) {
        value = Native.path(item.id, item.trash)?.let { loadAnimation(it, maxEdge, cover) }
    }
    DisposableEffect(animation) {
        animation?.apply { repeatCount = AnimatedImageDrawable.REPEAT_INFINITE; start() }
        onDispose { animation?.stop() }
    }
    return animation
}

/**
 * An animated GIF or WebP in the viewer: the still preview first, then the animation
 * once decoded, zoomable like any photo. (The previews themselves are stills.)
 */
@Composable
fun AnimatedImage(
    item: app.pixelg.core.MediaItem,
    onTap: () -> Unit,
    onZoomed: (Boolean) -> Unit,
    current: Boolean = true,
    carry: ZoomCarry? = null,
) {
    ZoomableImage(item, onTap, onZoomed, animation = rememberAnimation(item, 2048), current = current, carry = carry)
}

/**
 * A video, played with Media3 (ExoPlayer), which handles MP4, MOV, WebM and MKV
 * directly, so nothing needs repackaging as it does for browsers.
 *
 * With `onFullscreen`, the controls get a full-screen button. While `fullscreen`, the
 * screen turns to suit the video (landscape for wide videos, portrait for tall ones), and
 * goes back to how it was afterwards. The controls keep clear of the navigation bar and
 * display cutouts, which the app otherwise draws under (edge to edge).
 */
@OptIn(UnstableApi::class)
@Composable
fun VideoPlayer(
    item: app.pixelg.core.MediaItem,
    playing: Boolean,
    onEnded: (() -> Unit)? = null,
    fullscreen: Boolean = false,
    onFullscreen: ((Boolean) -> Unit)? = null,
) {
    val context = LocalContext.current
    val path = remember(item.id) { Native.path(item.id, item.trash) }
    if (!playing || path == null) {
        ZoomableImage(item, onTap = {}, onZoomed = {})
        return
    }
    val player = remember(item.id) {
        ExoPlayer.Builder(context).build().apply {
            // By default Media3 asks the display to run at the video's frame rate (say 30 Hz
            // instead of 120). That request belongs to the video surface and can outlive the
            // player when it is released mid-swipe, which left the whole app choppy until
            // another video played and cleared it. Phone videos look the same without it.
            setVideoChangeFrameRateStrategy(C.VIDEO_CHANGE_FRAME_RATE_STRATEGY_OFF)
            setMediaItem(MediaItem.fromUri(Uri.fromFile(File(path))))
            prepare()
            playWhenReady = true
        }
    }
    // Not playing on behind an external player, or any other app.
    LifecycleEventEffect(Lifecycle.Event.ON_STOP) { player.pause() }
    // The size as displayed (Media3 applies the rotation phones record portrait videos
    // with), so it decides the orientation better than the indexed width and height.
    var videoSize by remember(item.id) { mutableStateOf<VideoSize?>(null) }
    DisposableEffect(player) {
        val listener = object : androidx.media3.common.Player.Listener {
            override fun onPlaybackStateChanged(state: Int) {
                if (state == androidx.media3.common.Player.STATE_ENDED) onEnded?.invoke()
            }
            override fun onVideoSizeChanged(size: VideoSize) {
                if (size.width > 0 && size.height > 0) videoSize = size
            }
        }
        player.addListener(listener)
        onDispose {
            player.removeListener(listener)
            player.release()
        }
    }
    if (fullscreen) {
        val size = videoSize
        val wide = size?.let { it.width * it.pixelWidthHeightRatio / it.height }
            ?: item.width?.let { w -> item.height?.let { h -> w.toFloat() / h } }
        FitOrientation(
            when {
                wide == null || wide == 1f -> null
                wide > 1f -> ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
                else -> ActivityInfo.SCREEN_ORIENTATION_SENSOR_PORTRAIT
            },
        )
    }
    val toggle by rememberUpdatedState(onFullscreen)
    AndroidView(
        factory = {
            PlayerView(it).apply {
                this.player = player
                setShowNextButton(false)
                setShowPreviousButton(false)
                if (onFullscreen != null) setFullscreenButtonClickListener { on -> toggle?.invoke(on) }
            }
        },
        update = { if (onFullscreen != null) it.setFullscreenButtonState(fullscreen) },
        // Detach the surface while it is still valid, before the player is released.
        onRelease = { it.player = null },
        modifier = Modifier
            .fillMaxSize()
            .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Bottom + WindowInsetsSides.Horizontal)),
    )
}

/** Asks for `orientation` (unless null) while composed, then restores the previous one. */
@Composable
private fun FitOrientation(orientation: Int?) {
    val view = LocalView.current
    DisposableEffect(orientation) {
        val activity = view.context as? Activity
        val before = activity?.requestedOrientation
        if (activity != null && orientation != null) activity.requestedOrientation = orientation
        onDispose { if (activity != null && before != null) activity.requestedOrientation = before }
    }
}
