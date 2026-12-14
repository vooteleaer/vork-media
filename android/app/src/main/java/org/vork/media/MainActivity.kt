package org.vork.media

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.runtime.snapshotFlow
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.launch

/** Where the app is: a stack, the top shown. */
sealed class Screen {
    data object Home : Screen()
    /** Every film, series, home video, album or audiobook, a page at a time. */
    data class All(val shelf: Shelf, val title: String) : Screen()
    /** An item by its ID; [ns] the library of a file's record (read when it opens). */
    data class Details(val id: String, val ns: String? = null) : Screen()
    data object Downloaded : Screen()
    data object Settings : Screen()
    data object Search : Screen()
}

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (Startup.created == 0L) Startup.created = android.os.SystemClock.elapsedRealtime()
        setContent {
            MaterialTheme(colorScheme = darkColorScheme(primary = Color(0xFF8AB4F8), background = Color(0xFF101114), surface = Color(0xFF101114))) {
                Surface(Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.background) { App() }
            }
        }
    }
}

@Composable
fun App() {
    val stack = remember { mutableStateListOf<Screen>(Screen.Home) }
    // Where Home's lists were, kept while another screen shows.
    val homeLists = remember { HomeLists { androidx.compose.foundation.lazy.LazyListState() } }
    val scope = rememberCoroutineScope()
    val letIn = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) { Media.reload() }
    val go: (Screen) -> Unit = { stack.add(it) }
    BackHandler(stack.size > 1) { stack.removeAt(stack.lastIndex) }
    LaunchedEffect(Unit) {
        // Until vØrk storage answers (installed, let in, running), try again now and then.
        while (!Media.loaded) {
            Media.load()
            if (!Media.loaded) delay(5_000)
        }
    }
    // Changes from here or elsewhere (a new film, a position written on another
    // device): each view waits on vorkd and applies what it says, while on screen.
    val lifecycle = androidx.lifecycle.compose.LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(Unit) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            snapshotFlow { Media.generation }.collectLatest { Media.followAll() }
        }
    }
    val problem = Vork.problem
    if (!Media.loaded) {
        Column(Modifier.fillMaxSize().padding(32.dp), verticalArrangement = Arrangement.Center, horizontalAlignment = Alignment.CenterHorizontally) {
            val context = androidx.compose.ui.platform.LocalContext.current
            when (problem) {
                Vork.Problem.NOT_INSTALLED -> Setup(tr(R.string.not_installed), null) {}
                Vork.Problem.NOT_LET_IN -> Setup(tr(R.string.not_let_in), tr(R.string.choose_libraries)) { letIn.launch(Vork.letIn()) }
                Vork.Problem.NOT_RUNNING -> Setup(tr(R.string.not_running), tr(R.string.open_storage)) {
                    Vork.open(context)?.let { context.startActivity(it) }
                }
                null -> {
                    CircularProgressIndicator()
                    Text(if (Media.error.isNotEmpty()) Media.error else tr(R.string.reading), Modifier.padding(top = 16.dp))
                }
            }
        }
        return
    }
    // Back, top left, on every screen but the first: a phone with only gestures
    // has no button for it (a TV's remote has one, so none there).
    val context = androidx.compose.ui.platform.LocalContext.current
    val touch = remember { context.packageManager.hasSystemFeature(android.content.pm.PackageManager.FEATURE_TOUCHSCREEN) }
    Column(Modifier.fillMaxSize()) {
        if (touch && stack.size > 1) {
            androidx.compose.material3.IconButton(
                onClick = { stack.removeAt(stack.lastIndex) },
                modifier = Modifier.padding(start = 8.dp, top = 8.dp),
            ) {
                androidx.compose.material3.Icon(
                    androidx.compose.material.icons.Icons.AutoMirrored.Filled.ArrowBack,
                    contentDescription = tr(R.string.back),
                )
            }
        }
        Box(Modifier.weight(1f)) {
            when (val s = stack.last()) {
                Screen.Home -> Home(go, homeLists)
                is Screen.All -> AllOf(s, go)
                is Screen.Details -> Details(s.id, s.ns, go)
                Screen.Downloaded -> DownloadsScreen(go)
                Screen.Settings -> SettingsScreen { letIn.launch(Vork.letIn()) }
                Screen.Search -> SearchScreen(go)
            }
        }
        MiniPlayer()
    }
}

@Composable
private fun Setup(text: String, button: String?, onClick: () -> Unit) {
    Text(text, Modifier.widthIn(max = 520.dp), textAlign = TextAlign.Center, style = MaterialTheme.typography.titleMedium)
    if (button != null) Button(onClick = onClick, modifier = Modifier.padding(top = 24.dp)) { Text(button) }
}
