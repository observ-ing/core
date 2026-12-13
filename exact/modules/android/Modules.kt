package exact.app

import android.content.Context
import android.content.res.Configuration
import android.os.Build
import android.view.View
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.PhotoCamera
import androidx.compose.material.icons.filled.PhotoLibrary
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.FloatingActionButtonMenu
import androidx.compose.material3.FloatingActionButtonMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.ToggleFloatingActionButton
import androidx.compose.material3.ToggleFloatingActionButtonDefaults.animateIcon
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.rememberVectorPainter
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import dev.exact.canvas.NativeModule
import dev.exact.canvas.NativeModules
import java.util.WeakHashMap
import org.json.JSONObject

class Modules : NativeModules {
    override val modules: Map<String, NativeModule> = mapOf("observing-add-menu" to AddMenu, "observing-map" to ObservingMap)
}

/**
 * The new-observation button: Material 3's floating action button menu, as observ-ing-mobile's
 * Explore has it. It fills its box and draws only the button and, while open, its items at the bottom
 * end; a touch anywhere else in the box hits nothing in Compose, so Exact takes it.
 *
 * Props: `camera`, "true" to offer Take Photo. Each item fires `message` with "camera", "photos" or
 * "blank".
 */
internal object AddMenu : NativeModule {
    private val emits = WeakHashMap<View, (String, String) -> Unit>()
    private val cameras = WeakHashMap<View, MutableState<Boolean>>()

    override fun create(context: Context, props: JSONObject): View = ComposeView(context).apply {
        val camera = mutableStateOf(props.optString("camera") == "true")
        cameras[this] = camera
        val view = this
        setContent {
            MaterialTheme(colorScheme = scheme(context)) {
                Menu(camera.value) { item -> emits[view]?.invoke("message", item) }
            }
        }
    }

    override fun update(view: View, props: JSONObject) {
        cameras[view]?.value = props.optString("camera") == "true"
    }

    override fun events(view: View, emit: (String, String) -> Unit) {
        emits[view] = emit
    }

    override fun destroy(view: View) {
        (view as ComposeView).disposeComposition()
        emits.remove(view)
        cameras.remove(view)
    }

    // Dynamic color from Android 12, as Material's own components take it; the baseline scheme before.
    private fun scheme(context: Context) = run {
        val dark = (context.resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK) ==
            Configuration.UI_MODE_NIGHT_YES
        when {
            Build.VERSION.SDK_INT >= 31 && dark -> dynamicDarkColorScheme(context)
            Build.VERSION.SDK_INT >= 31 -> dynamicLightColorScheme(context)
            dark -> darkColorScheme()
            else -> lightColorScheme()
        }
    }
}

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun Menu(camera: Boolean, choose: (String) -> Unit) {
    var expanded by rememberSaveable { mutableStateOf(false) }
    BackHandler(expanded) { expanded = false }
    fun pick(item: String) {
        expanded = false
        choose(item)
    }
    Box(Modifier.fillMaxSize()) {
        FloatingActionButtonMenu(
            expanded = expanded,
            modifier = Modifier.align(Alignment.BottomEnd),
            button = {
                ToggleFloatingActionButton(
                    checked = expanded,
                    onCheckedChange = { expanded = it },
                    modifier = Modifier.semantics {
                        contentDescription = "New observation"
                        stateDescription = if (expanded) "Expanded" else "Collapsed"
                    },
                ) {
                    val imageVector by remember {
                        derivedStateOf { if (checkedProgress > 0.5f) Icons.Filled.Close else Icons.Filled.Add }
                    }
                    Icon(
                        painter = rememberVectorPainter(imageVector),
                        contentDescription = null,
                        modifier = Modifier.animateIcon(checkedProgress = { checkedProgress }),
                    )
                }
            },
        ) {
            if (camera) Item(Icons.Filled.PhotoCamera, "Take photo") { pick("camera") }
            Item(Icons.Filled.PhotoLibrary, "Choose photos") { pick("photos") }
            Item(Icons.Filled.Edit, "No photo") { pick("blank") }
        }
    }
}

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun androidx.compose.material3.FloatingActionButtonMenuScope.Item(
    icon: ImageVector,
    label: String,
    onClick: () -> Unit,
) {
    FloatingActionButtonMenuItem(
        onClick = onClick,
        icon = { Icon(icon, null) },
        text = { Text(label) },
    )
}
