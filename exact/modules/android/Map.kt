package exact.app

import android.annotation.SuppressLint
import android.content.Context
import android.content.res.Configuration
import android.os.Bundle
import android.view.MotionEvent
import android.view.View
import dev.exact.canvas.NativeModule
import dev.exact.canvas.ViewLifecycle
import java.util.Locale
import java.util.WeakHashMap
import org.json.JSONObject
import org.maplibre.android.MapLibre
import org.maplibre.android.annotations.Marker
import org.maplibre.android.annotations.MarkerOptions
import org.maplibre.android.camera.CameraPosition
import org.maplibre.android.camera.CameraUpdateFactory
import org.maplibre.android.geometry.LatLng
import org.maplibre.android.maps.MapLibreMap
import org.maplibre.android.maps.MapLibreMapOptions
import org.maplibre.android.maps.MapView

/** The same basemaps the observ.ing website and observ-ing-mobile use. */
private fun mapStyle(dark: Boolean): String {
    val name = if (dark) "dark-matter" else "voyager"
    return "https://basemaps.cartocdn.com/gl/$name-gl-style/style.json"
}

/**
 * A MapLibre map, in place of @exact/maps' Google map on Android, so the app needs no Maps key
 * and no Play services.
 *
 * Props: `latitude`, `longitude` and `zoomLevel` place the camera, which moves only when one of them
 * changes, so a person's pan is kept; `pinned`, "true" for a pin at that centre. When a pan or
 * zoom by the person comes to rest, `message` fires with "<latitude>,<longitude>,<zoom>"; a
 * camera moved by props says nothing.
 */
internal object ObservingMap : NativeModule {
    private class Entry(val view: MapView) {
        var map: MapLibreMap? = null
        var emit: ((String, String) -> Unit)? = null
        var props = JSONObject()
        var applied: Triple<Double, Double, Double>? = null
        var marker: Marker? = null
        var gesture = false
        var destroyed = false
    }

    private val entries = WeakHashMap<View, Entry>()

    private fun camera(props: JSONObject) = Triple(
        props.optDouble("latitude", 0.0),
        props.optDouble("longitude", 0.0),
        props.optDouble("zoomLevel", 2.0),
    )

    override fun create(context: Context, props: JSONObject): View {
        MapLibre.getInstance(context)
        val (lat, lng, zoom) = camera(props)
        // A TextureView, not the default SurfaceView in its own window layer, so the map moves
        // and clips with Exact's drawing around it.
        val options = MapLibreMapOptions.createFromAttributes(context)
            .textureMode(true)
            .camera(CameraPosition.Builder().target(LatLng(lat, lng)).zoom(zoom).build())
        val view = Pannable(context, options)
        entries[view] = Entry(view).also {
            it.props = props
            it.applied = Triple(lat, lng, zoom)
        }
        return view
    }

    override fun update(view: View, props: JSONObject) {
        val entry = entries[view] ?: return
        entry.props = props
        entry.map?.let { apply(entry, it) }
    }

    override fun events(view: View, emit: (String, String) -> Unit) {
        entries[view]?.emit = emit
    }

    override fun dragAxes(view: View): Int =
        NativeModule.DRAG_HORIZONTAL or NativeModule.DRAG_VERTICAL

    override fun lifecycle(view: View, event: ViewLifecycle, state: Bundle?) {
        val entry = entries[view] ?: return
        if (entry.destroyed) return
        val map = entry.view
        when (event) {
            ViewLifecycle.CREATE -> {
                map.onCreate(state)
                map.getMapAsync { ready(entry, it) }
            }
            ViewLifecycle.START -> map.onStart()
            ViewLifecycle.RESUME -> map.onResume()
            ViewLifecycle.PAUSE -> map.onPause()
            ViewLifecycle.STOP -> map.onStop()
            ViewLifecycle.DESTROY -> {
                entry.destroyed = true
                map.onDestroy()
            }
            ViewLifecycle.SAVE_INSTANCE_STATE -> state?.let(map::onSaveInstanceState)
            ViewLifecycle.LOW_MEMORY -> map.onLowMemory()
        }
    }

    override fun destroy(view: View) {
        entries.remove(view)
    }

    private fun ready(entry: Entry, map: MapLibreMap) {
        if (entry.destroyed) return
        val dark = (entry.view.context.resources.configuration.uiMode and
            Configuration.UI_MODE_NIGHT_MASK) == Configuration.UI_MODE_NIGHT_YES
        map.setStyle(mapStyle(dark)) {
            if (entry.destroyed) return@setStyle
            entry.map = map
            map.addOnCameraMoveStartedListener { reason ->
                entry.gesture = reason == MapLibreMap.OnCameraMoveStartedListener.REASON_API_GESTURE
            }
            map.addOnCameraIdleListener {
                if (!entry.gesture) return@addOnCameraIdleListener
                entry.gesture = false
                val at = map.cameraPosition
                val target = at.target ?: return@addOnCameraIdleListener
                entry.emit?.invoke(
                    "message",
                    String.format(Locale.ROOT, "%.6f,%.6f,%.2f", target.latitude, target.longitude, at.zoom),
                )
            }
            entry.applied = null
            apply(entry, map)
        }
    }

    private fun apply(entry: Entry, map: MapLibreMap) {
        val (lat, lng, zoom) = camera(entry.props)
        val next = Triple(lat, lng, zoom)
        val previous = entry.applied
        if (previous != next) {
            entry.applied = next
            map.moveCamera(
                if (previous == null || previous.third != zoom) {
                    CameraUpdateFactory.newLatLngZoom(LatLng(lat, lng), zoom)
                } else {
                    CameraUpdateFactory.newLatLng(LatLng(lat, lng))
                },
            )
        }
        val wanted = entry.props.optString("pinned") == "true"
        val marker = entry.marker
        when {
            !wanted && marker != null -> {
                map.removeMarker(marker)
                entry.marker = null
            }
            wanted && marker == null ->
                entry.marker = map.addMarker(MarkerOptions().position(LatLng(lat, lng)))
            wanted && marker != null && marker.position != LatLng(lat, lng) ->
                marker.position = LatLng(lat, lng)
        }
    }

    /** Keeps a drag that starts on the map from going to a scroller around it. */
    @SuppressLint("ViewConstructor")
    private class Pannable(context: Context, options: MapLibreMapOptions) : MapView(context, options) {
        override fun dispatchTouchEvent(event: MotionEvent): Boolean {
            if (event.actionMasked == MotionEvent.ACTION_DOWN) parent?.requestDisallowInterceptTouchEvent(true)
            return super.dispatchTouchEvent(event)
        }
    }
}
