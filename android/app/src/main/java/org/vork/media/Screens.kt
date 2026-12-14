@file:OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)

package org.vork.media

import androidx.compose.foundation.shape.CircleShape
import androidx.compose.ui.composed
import android.graphics.Bitmap
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Album
import androidx.compose.material.icons.filled.ArrowDropDown
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.DownloadDone
import androidx.compose.material.icons.filled.Headphones
import androidx.compose.material.icons.filled.Movie
import androidx.compose.material.icons.filled.MusicNote
import androidx.compose.material.icons.filled.Person
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Replay
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.Shuffle
import androidx.compose.material.icons.filled.Tv
import androidx.compose.material.icons.filled.Videocam
import androidx.compose.material3.Button
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.snapshotFlow
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.flow.first
import org.json.JSONObject
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.material.icons.filled.Search
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.scale
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch

private val CARD = 150.dp

private fun icon(k: Kind): ImageVector = when (k) {
    Kind.MOVIE, Kind.MOVIES -> Icons.Filled.Movie
    Kind.VIDEO, Kind.VIDEOS -> Icons.Filled.Videocam
    Kind.SERIES, Kind.SEASON, Kind.EPISODE, Kind.SHOWS -> Icons.Filled.Tv
    Kind.ARTIST -> Icons.Filled.Person
    Kind.ALBUM, Kind.MUSIC -> Icons.Filled.Album
    Kind.TRACK -> Icons.Filled.MusicNote
    Kind.BOOK, Kind.BOOKS -> Icons.Filled.Headphones
}

/** A picture from vØrk storage, or the kind's icon while there's none. */
@Composable
fun Picture(img: Img?, kind: Kind, side: Int, modifier: Modifier = Modifier) {
    val bitmap by produceState<Bitmap?>(img?.let { Images.cached(it, side) }, img) {
        if (img != null && value == null) value = Images.load(img, side)
    }
    Box(modifier.background(Color(0xFF23252B)), contentAlignment = Alignment.Center) {
        val b = bitmap
        if (b != null) Image(b.asImageBitmap(), null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
        else Icon(icon(kind), null, Modifier.size(40.dp), tint = Color(0xFF6B6F78))
    }
}

/** An item as a card: its poster or cover, how far it was played, its name. Focusable for a TV remote. */
@Composable
fun Card(item: Item, width: Dp = CARD, focus: FocusRequester? = null, onClick: () -> Unit) {
    var focused by remember { mutableStateOf(false) }
    val grow by animateFloatAsState(if (focused) 1.06f else 1f, label = "focus")
    val play = Media.plays[item.id]
    val done = item.kind.playable && play?.played == true
    // A picture of its own, else its folder's, looked for once it shows.
    var image by remember(item.id, item.image) { mutableStateOf(Pictures.cached(item)) }
    LaunchedEffect(item.id, item.image) { if (image == null) image = Pictures.of(item) }
    Column(
        Modifier.width(width).scale(grow)
            .then(if (focus != null) Modifier.focusRequester(focus) else Modifier)
            .onFocusChanged { focused = it.isFocused }
            .clickable(onClick = onClick)
            .padding(6.dp),
    ) {
        Box(
            Modifier.fillMaxWidth().aspectRatio(if (item.kind.tall) 2f / 3f else 1f).clip(RoundedCornerShape(8.dp))
                .border(if (focused) 3.dp else 0.dp, if (focused) MaterialTheme.colorScheme.primary else Color.Transparent, RoundedCornerShape(8.dp)),
        ) {
            Picture(image, item.kind, 400, Modifier.fillMaxSize())
            if (image == null) {
                Text(item.name, Modifier.align(Alignment.BottomCenter).padding(8.dp), style = MaterialTheme.typography.labelMedium, textAlign = TextAlign.Center, maxLines = 3, overflow = TextOverflow.Ellipsis)
            }
            if (play != null && play.resumable) {
                LinearProgressIndicator(progress = { play.progress }, Modifier.align(Alignment.BottomCenter).fillMaxWidth().height(4.dp))
            }
            if (done) Icon(Icons.Filled.CheckCircle, tr(R.string.played), Modifier.align(Alignment.TopEnd).padding(6.dp), tint = MaterialTheme.colorScheme.primary)
            if (Downloads.state(item) == 1f) Icon(Icons.Filled.DownloadDone, tr(R.string.downloaded), Modifier.align(Alignment.TopStart).padding(6.dp), tint = Color.White)
        }
        Text(item.name, Modifier.padding(top = 6.dp), maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyMedium)
        val sub = item.subtitle
        if (sub.isNotEmpty()) Text(sub, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

/** Home's first cards of a row view (its first page is read when it opens). */
private fun firstItems(src: RowSource?, n: Int): List<Item> {
    if (src == null) return emptyList()
    src.version
    return (0 until minOf(src.total, n)).mapNotNull { i -> src.peek(i)?.let(::itemOf) }
}

/** Home's first cards of a group view. */
private fun firstGroups(src: GroupSource?, shelf: Shelf, n: Int): List<Item> {
    if (src == null) return emptyList()
    src.version
    return (0 until minOf(src.total, n)).mapNotNull { i -> src.peek(i)?.let { groupItem(shelf, it) } }
}

/** A Home row: its title, its first cards, how many there are, and the screen with them all. */
private class Shelfrow(val title: String, val items: List<Item>, val total: Int, val all: Screen?)

@Composable
private fun RowOf(row: Shelfrow, go: (Screen) -> Unit, state: LazyListState, focusAt: Int?, focus: FocusRequester) {
    if (row.items.isEmpty()) return
    Row(Modifier.padding(start = 24.dp, top = 20.dp, end = 24.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(row.title, style = MaterialTheme.typography.titleLarge, modifier = Modifier.weight(1f))
        if (row.all != null) OutlinedButton(onClick = { go(row.all) }, Modifier.focusRing()) { Text(tr(R.string.all_n, row.total)) }
    }
    // Keyed by the item, not its place: a card put in before the one in focus leaves the focus where it was.
    val keys = stableKeys(row.items.mapIndexed { i, it -> i to it.id })
    LazyRow(state = state, contentPadding = PaddingValues(horizontal = 18.dp)) {
        itemsIndexed(row.items, key = { i, _ -> keys[i] ?: "#$i" }) { i, item ->
            Card(item, focus = if (i == focusAt) focus else null) { open(item, go) }
        }
    }
}

/** A card opened: its details (a film, a series, an album…). */
fun open(item: Item, go: (Screen) -> Unit) {
    Media.know(item)
    Media.focusOn = item.id
    go(Screen.Details(item.id, item.file?.ns))
}

/**
 * Where Home's lists were: held by the app while another screen shows
 * (Home leaves the composition then), so coming back finds the card opened;
 * started over when the views are opened anew.
 */
typealias HomeLists = Lists<LazyListState>

@Composable
fun Home(go: (Screen) -> Unit, held: HomeLists) {
    val lists = held.at(Media.generation)
    val focus = remember { FocusRequester() }
    val context = LocalContext.current
    val n = 40
    val rows = listOf(
        Shelfrow(tr(R.string.continue_), Media.continuing, Media.continuing.size, null),
        Shelfrow(tr(R.string.next_up), Media.nextUp, Media.nextUp.size, null),
        Shelfrow(tr(R.string.recently_added), firstItems(Media.recent, 20), Media.recent?.total ?: 0, null),
        Shelfrow(tr(R.string.films), firstItems(Media.films, n), Media.films?.total ?: 0, Screen.All(Shelf.FILMS, tr(R.string.films))),
        Shelfrow(tr(R.string.series), firstGroups(Media.series, Shelf.SERIES, n), Media.series?.total ?: 0, Screen.All(Shelf.SERIES, tr(R.string.series))),
        Shelfrow(tr(R.string.home_videos), firstItems(Media.videos, n), Media.videos?.total ?: 0, Screen.All(Shelf.VIDEOS, tr(R.string.home_videos))),
        Shelfrow(tr(R.string.music), firstGroups(Media.albums, Shelf.ALBUMS, n), Media.albums?.total ?: 0, Screen.All(Shelf.ALBUMS, tr(R.string.albums))),
        Shelfrow(tr(R.string.audiobooks), firstGroups(Media.books, Shelf.BOOKS, n), Media.books?.total ?: 0, Screen.All(Shelf.BOOKS, tr(R.string.audiobooks))),
    ).filter { it.items.isNotEmpty() }
    // The card the remote goes to: the one opened last, when it's still here; else the first.
    val target = focusTarget(rows.map { r -> r.items.map { it.id } }, Media.focusOn)
    var inside by remember { mutableStateOf(false) }
    val notSorted = Media.counts.values.sumOf { it.notSorted }
    LazyColumn(Modifier.fillMaxSize().onFocusChanged { inside = it.hasFocus }, state = lists.column, contentPadding = PaddingValues(bottom = 32.dp)) {
        item(key = "head") {
            Row(Modifier.fillMaxWidth().padding(start = 24.dp, top = 20.dp, end = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                Text("vØrk Media", style = MaterialTheme.typography.headlineMedium, fontWeight = FontWeight.Bold, modifier = Modifier.weight(1f))
                IconButton(onClick = { go(Screen.Search) }, Modifier.focusRing()) { Icon(Icons.Filled.Search, tr(R.string.search)) }
                IconButton(onClick = { PlayerActivity.nowPlaying(context) }, Modifier.focusRing()) { Icon(Icons.Filled.Headphones, tr(R.string.now_playing)) }
                IconButton(onClick = { go(Screen.Downloaded) }, Modifier.focusRing()) { Icon(Icons.Filled.Download, tr(R.string.downloads)) }
                IconButton(onClick = { Media.refresh() }, Modifier.focusRing()) { Icon(Icons.Filled.Refresh, tr(R.string.read_again)) }
                IconButton(onClick = { go(Screen.Settings) }, Modifier.focusRing()) { Icon(Icons.Filled.Settings, tr(R.string.settings)) }
            }
            if (Media.error.isNotEmpty()) Text(Media.error, Modifier.padding(horizontal = 24.dp), color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall)
            // Review Focus 4: files vØrk storage hasn't sorted yet show nowhere; say how many.
            if (notSorted > 0) Text(tr(R.string.not_sorted_hint, notSorted), Modifier.padding(horizontal = 24.dp), color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodySmall)
        }
        rows.forEachIndexed { i, row ->
            item(key = row.title) { RowOf(row, go, lists.row(row.title), target?.takeIf { it.first == i }?.second, focus) }
        }
        if (rows.isEmpty()) item(key = "empty") {
            if (Media.opening) LinearProgressIndicator(Modifier.fillMaxWidth().padding(24.dp))
            else Text(tr(R.string.nothing_to_play), Modifier.padding(24.dp))
        }
    }
    if (rows.isNotEmpty()) SideEffect { Startup.firstRows() }
    // The remote goes to a card once there are cards; only once: a row's live change doesn't move it.
    val now by rememberUpdatedState(Triple(target, rows.map { it.title }, rows.map { r -> r.items.map { it.id } }))
    LaunchedEffect(Unit) {
        snapshotFlow { now.first }.first { it != null }
        // Its row and place brought on screen first: a card not composed can't take focus.
        suspend fun bring(first: Boolean): Boolean {
            val (t, titles, ids) = now
            // The first card, worked out here: the target in composition follows only after a recomposition.
            val (r, c) = (if (first) focusTarget(ids, null) else t) ?: return false
            val column = lists.column
            if (column.layoutInfo.visibleItemsInfo.none { it.key == titles[r] }) column.scrollToItem(1 + r)
            val row = lists.row(titles[r])
            if (row.layoutInfo.visibleItemsInfo.none { it.index == c }) row.scrollToItem(c)
            androidx.compose.runtime.withFrameNanos { }
            return try {
                focus.requestFocus()
                true
            } catch (e: IllegalStateException) {
                false
            }
        }
        val asked = bring(first = false)
        kotlinx.coroutines.delay(150)
        if (!asked || !inside) {
            // Not taken (the card gone meanwhile): the first card.
            Media.focusOn = null
            lists.column.scrollToItem(0)
            // Home recomposes with the requester on the first card (focusOn is state) before it's asked.
            androidx.compose.runtime.withFrameNanos { }
            bring(first = true)
        }
    }
}

/**
 * Reads what a list shows: the first and last positions on screen, when
 * their page isn't held (a windowed view; a whole one has them all).
 */
@Composable
fun LoadVisible(source: Any, visible: () -> List<Int>) {
    // Its error goes once a read works again.
    val trouble = remember(source) { Media.Trouble() }
    DisposableEffect(source) { onDispose { trouble.over() } }
    LaunchedEffect(source) {
        snapshotFlow {
            val v = when (source) {
                is RowSource -> source.version
                is GroupSource -> source.version
                else -> 0
            }
            v to visible()
        }.collect { (version, shown) ->
            if (version == 0) return@collect
            for (i in listOfNotNull(shown.minOrNull(), shown.maxOrNull()).distinct()) {
                try {
                    when (source) {
                        is RowSource -> if (i < source.total && source.peek(i) == null) source.ensure(i)
                        is GroupSource -> if (i < source.total && source.peek(i) == null) source.ensure(i)
                    }
                    trouble.over()
                } catch (e: kotlinx.coroutines.CancellationException) {
                    throw e
                } catch (e: Exception) {
                    trouble.show(e)
                }
            }
        }
    }
}

/** A row view of its own for a screen: followed while the screen is on (opened by its loop), let go when it leaves. */
@Composable
private fun ownRows(key: Any, spec: () -> JSONObject?): RowSource? {
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val src = remember(key, Media.generation) { spec()?.let { Media.rows(it) } }
    DisposableEffect(src) { onDispose { src?.let { Media.release(it) } } }
    LaunchedEffect(src) {
        if (src != null) lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) { Media.follow(src, rows = true) }
    }
    return src
}

/** A group view of its own for a screen (an artist's albums), as [ownRows]. */
@Composable
private fun ownGroups(key: Any, spec: () -> JSONObject?): GroupSource? {
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val src = remember(key, Media.generation) { spec()?.let { Media.groups(it) } }
    DisposableEffect(src) { onDispose { src?.let { Media.release(it) } } }
    LaunchedEffect(src) {
        if (src != null) lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) { Media.follow(src) }
    }
    return src
}

/** A placeholder where a card's row isn't read yet. */
@Composable
private fun Blank(tall: Boolean) {
    Box(Modifier.width(CARD).padding(6.dp).aspectRatio(if (tall) 2f / 3f else 1f).clip(RoundedCornerShape(8.dp)).background(Color(0xFF1A1C21)))
}

/** The cards of a row view, a page read as it comes on screen. [click] gets the row and its item (a song opens its album). */
@Composable
fun RowGrid(src: RowSource, go: (Screen) -> Unit, click: (Row, Item) -> Unit = { _, it -> open(it, go) }) {
    val grid = rememberLazyGridState()
    LoadVisible(src, { grid.layoutInfo.visibleItemsInfo.map { it.index } })
    val keys = remember(src, src.version) { stableKeys(src.held().map { (p, r) -> p to "${r.library}|${r.id}" }) }
    LazyVerticalGrid(GridCells.Adaptive(CARD), state = grid, contentPadding = PaddingValues(horizontal = 18.dp, vertical = 8.dp)) {
        items(src.total, key = { i -> keys[i] ?: "#$i" }) { i ->
            src.version
            val r = src.peek(i)
            val item = r?.let(::itemOf)
            if (r == null || item == null) Blank(true) else Card(item, width = CARD) { click(r, item) }
        }
    }
}

/** The cards of a group view (series, albums, books, artists). */
@Composable
fun GroupGrid(src: GroupSource, shelf: Shelf, go: (Screen) -> Unit) {
    val grid = rememberLazyGridState()
    LoadVisible(src, { grid.layoutInfo.visibleItemsInfo.map { it.index } })
    val keys = remember(src, src.version) { stableKeys(src.heldAt().map { (p, g) -> p to g.value }) }
    LazyVerticalGrid(GridCells.Adaptive(CARD), state = grid, contentPadding = PaddingValues(horizontal = 18.dp, vertical = 8.dp)) {
        items(src.total, key = { i -> keys[i] ?: "#$i" }) { i ->
            src.version
            val g = src.peek(i)
            if (g == null) Blank(shelf == Shelf.SERIES) else groupItem(shelf, g).let { item -> Card(item, width = CARD) { open(item, go) } }
        }
    }
}

@Composable
fun AllOf(s: Screen.All, go: (Screen) -> Unit) {
    // Music by album or by artist.
    var shelf by remember(s) { mutableStateOf(s.shelf) }
    val rows = ownRows(s.shelf) { Media.specOf(s.shelf) }
    val artists = ownGroups(shelf == Shelf.ARTISTS) { if (shelf == Shelf.ARTISTS) GroupSpec.artists() else null }
    Column(Modifier.fillMaxSize()) {
        Row(Modifier.fillMaxWidth().padding(start = 24.dp, top = 20.dp, end = 24.dp, bottom = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(if (shelf == Shelf.ARTISTS) tr(R.string.artists) else s.title, style = MaterialTheme.typography.headlineSmall, modifier = Modifier.weight(1f))
            if (s.shelf == Shelf.ALBUMS) {
                FilterChip(selected = shelf == Shelf.ALBUMS, onClick = { shelf = Shelf.ALBUMS }, label = { Text(tr(R.string.albums)) }, modifier = Modifier.focusRing().padding(end = 8.dp))
                FilterChip(selected = shelf == Shelf.ARTISTS, onClick = { shelf = Shelf.ARTISTS }, label = { Text(tr(R.string.artists)) }, modifier = Modifier.focusRing())
            }
        }
        val groups = if (shelf == Shelf.ARTISTS) artists else Media.groupsOf(shelf)
        when {
            rows != null -> RowGrid(rows, go)
            groups != null -> GroupGrid(groups, shelf, go)
        }
    }
}

@Composable
fun SearchScreen(go: (Screen) -> Unit) {
    var query by remember { mutableStateOf("") }
    var asked by remember { mutableStateOf("") }
    val field = remember { FocusRequester() }
    // Asked once typing pauses; words of 2 characters or more.
    LaunchedEffect(query) {
        kotlinx.coroutines.delay(300)
        asked = query.trim().takeIf { q -> q.split(Regex("\\s+")).any { it.length >= 2 } }.orEmpty()
    }
    val found = ownRows(asked) { if (asked.isEmpty()) null else Spec.search(asked) }
    Column(Modifier.fillMaxSize()) {
        androidx.compose.material3.OutlinedTextField(
            value = query,
            onValueChange = { query = it },
            placeholder = { Text(tr(R.string.search_hint)) },
            leadingIcon = { Icon(Icons.Filled.Search, null) },
            singleLine = true,
            modifier = Modifier.fillMaxWidth().padding(start = 24.dp, end = 24.dp, top = 16.dp).focusRequester(field),
        )
        if (found != null && found.version > 0 && found.total == 0) Text(tr(R.string.nothing_found), Modifier.padding(24.dp))
        // A song opens its album.
        if (found != null) RowGrid(found, go) { r, item -> open(if (item.kind == Kind.TRACK) albumOf(r) ?: item else item, go) }
    }
    LaunchedEffect(Unit) { runCatching { field.requestFocus() } }
}

@Composable
fun Details(id: String, ns: String?, go: (Screen) -> Unit) {
    var item by remember(id) { mutableStateOf(Media.item(id)) }
    var read by remember(id) { mutableStateOf(false) }
    // A file's own record and its folder's pictures and subtitles, read when it opens (a row carries neither).
    LaunchedEffect(id) {
        val at = item?.file?.ns ?: ns
        if (at != null && (item == null || item?.file != null)) Media.fetch(at, id)?.let { item = it }
        read = true
    }
    val it = item ?: run {
        if (read) Text(tr(R.string.gone), Modifier.padding(24.dp)) else LinearProgressIndicator(Modifier.fillMaxWidth())
        return
    }
    when (it.kind) {
        Kind.SERIES, Kind.SEASON -> SeriesDetails(it, go)
        Kind.ALBUM -> AlbumDetails(it)
        Kind.ARTIST -> {
            val albums = ownGroups(it.id) { it.group?.let { a -> GroupSpec.artistAlbums(a) } }
            Column(Modifier.fillMaxSize()) {
                Text(it.name, Modifier.padding(start = 24.dp, top = 20.dp, bottom = 8.dp), style = MaterialTheme.typography.headlineSmall)
                if (albums != null) GroupGrid(albums, Shelf.ALBUMS, go)
            }
        }
        else -> PlayableDetails(it, go)
    }
}

@Composable
private fun Header(item: Item, content: @Composable () -> Unit) {
    // Side by side on a TV or a tablet; the picture above the text on a phone held upright.
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        val narrow = maxWidth < 600.dp
        val picture = @Composable { w: androidx.compose.ui.unit.Dp ->
            Picture(item.image, item.kind, 600, Modifier.width(w).aspectRatio(if (item.kind.wide) 16f / 9f else if (item.kind.tall) 2f / 3f else 1f).clip(RoundedCornerShape(10.dp)))
        }
        val text = @Composable {
            Text(item.name, style = MaterialTheme.typography.headlineMedium, fontWeight = FontWeight.Bold)
            val sub = item.subtitle
            if (sub.isNotEmpty()) Text(sub, style = MaterialTheme.typography.titleMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            if (item.possibleMatch) Text(tr(R.string.possible_match), style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.tertiary)
            Spacer(Modifier.height(16.dp))
            content()
            item.overview?.let {
                Spacer(Modifier.height(16.dp))
                Text(it, style = MaterialTheme.typography.bodyLarge)
            }
        }
        if (narrow) Column(Modifier.fillMaxWidth().padding(20.dp)) {
            picture(if (item.kind.wide) 320.dp else if (item.kind.tall) 160.dp else 200.dp)
            Spacer(Modifier.height(16.dp))
            text()
        } else Row(Modifier.fillMaxWidth().padding(24.dp)) {
            picture(if (item.kind.wide) 360.dp else if (item.kind.tall) 200.dp else 240.dp)
            Column(Modifier.padding(start = 24.dp).weight(1f)) { text() }
        }
    }
}

@Composable
private fun DownloadButton(item: Item) {
    val state = Downloads.state(item)
    when {
        state == null -> OutlinedButton(onClick = { Downloads.download(item) }, Modifier.focusRing()) {
            Icon(Icons.Filled.Download, null)
            Text(tr(R.string.download))
        }
        state >= 1f -> OutlinedButton(onClick = { Downloads.remove(item) }, Modifier.focusRing()) {
            Icon(Icons.Filled.Delete, null)
            Text(tr(R.string.remove_download))
        }
        else -> OutlinedButton(onClick = { Downloads.remove(item) }, Modifier.focusRing()) { Text(tr(R.string.downloading_stop, (state * 100).toInt())) }
    }
}

@Composable
private fun PlayableDetails(item: Item, go: (Screen) -> Unit) {
    val context = LocalContext.current
    val play = Media.plays[item.id]
    val focus = remember { FocusRequester() }
    LazyColumn(Modifier.fillMaxSize()) {
        item {
            Header(item) {
                FlowRow(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (play != null && play.resumable) {
                        Button(onClick = { PlayerActivity.play(context, item) }, Modifier.focusRing().focusRequester(focus)) {
                            Icon(Icons.Filled.PlayArrow, null)
                            Text(tr(R.string.resume_from, duration(play.positionMs / 1000)))
                        }
                        OutlinedButton(onClick = { PlayerActivity.play(context, item, from = 0) }, Modifier.focusRing()) {
                            Icon(Icons.Filled.Replay, null)
                            Text(tr(R.string.from_start))
                        }
                    } else {
                        Button(onClick = { PlayerActivity.play(context, item, from = 0) }, Modifier.focusRing().focusRequester(focus)) {
                            Icon(Icons.Filled.PlayArrow, null)
                            Text(tr(R.string.play))
                        }
                    }
                }
                Spacer(Modifier.height(12.dp))
                FlowRow(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    DownloadButton(item)
                    val played = play?.played == true
                    OutlinedButton(onClick = { Media.markPlayed(item, !played) }, Modifier.focusRing()) {
                        Icon(Icons.Filled.CheckCircle, null)
                        Text(tr(if (played) R.string.mark_unplayed else R.string.mark_played))
                    }
                }
                if (Downloads.error.isNotEmpty()) Text(Downloads.error, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall)
                Spacer(Modifier.height(16.dp))
                val f = item.file
                if (item.subtitles.isNotEmpty()) Text(tr(R.string.subtitles_list, item.subtitles.joinToString(", ") { it.label }), style = MaterialTheme.typography.bodyMedium)
                if (f != null) Text(
                    "${f.container.uppercase()} · ${size(f.size)} · ${f.ns}",
                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                val seriesName = item.seriesName
                if (item.kind == Kind.EPISODE && seriesName != null) {
                    Spacer(Modifier.height(12.dp))
                    OutlinedButton(onClick = { open(seriesItem(seriesName), go) }, Modifier.focusRing()) { Text(tr(R.string.all_of, seriesName)) }
                }
            }
        }
    }
    LaunchedEffect(Unit) { runCatching { focus.requestFocus() } }
}

@Composable
private fun SeriesDetails(item: Item, go: (Screen) -> Unit) {
    val context = LocalContext.current
    val series = if (item.kind == Kind.SEASON) Media.item(item.parent) ?: item else item
    val seasons = Media.childrenOf(series.id).sortedBy { if ((it.index ?: 0) == 0) Int.MAX_VALUE else it.index!! }
    var chosen by remember(item.id) { mutableStateOf(if (item.kind == Kind.SEASON) item.id else seasons.firstOrNull { s -> Media.childrenOf(s.id).any { Media.plays[it.id]?.played != true } }?.id ?: seasons.firstOrNull()?.id) }
    val episodes = chosen?.let { Media.childrenOf(it) }.orEmpty()
    val next = Media.episodesOf(series.id).firstOrNull { Media.plays[it.id]?.played != true }
    val focus = remember { FocusRequester() }
    LazyColumn(Modifier.fillMaxSize()) {
        item {
            Header(series) {
                val first = Media.episodesOf(series.id).firstOrNull()
                if (next != null) Button(onClick = { PlayerActivity.play(context, next) }, Modifier.focusRing().focusRequester(focus)) {
                    Icon(Icons.Filled.PlayArrow, null)
                    Text(tr(if (Media.plays[next.id]?.resumable == true) R.string.resume_ep else R.string.play_ep, next.parentIndex ?: 0, next.index ?: 0))
                } else if (first != null) Button(onClick = { PlayerActivity.play(context, first, from = 0) }, Modifier.focusRing().focusRequester(focus)) {
                    // All seen: once more from the first episode.
                    Icon(Icons.Filled.Replay, null)
                    Text(tr(R.string.watch_again_from, first.parentIndex ?: 0, first.index ?: 0))
                }
                Spacer(Modifier.height(12.dp))
                FlowRow(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    DownloadButton(series)
                }
            }
        }
        item {
            LazyRow(contentPadding = PaddingValues(horizontal = 24.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                items(seasons, key = { it.id }) { s ->
                    FilterChip(selected = s.id == chosen, onClick = { chosen = s.id }, label = { Text(s.name) })
                }
            }
        }
        items(episodes, key = { it.id }) { e -> EpisodeRow(e) { open(e, go) } }
    }
    LaunchedEffect(Unit) { runCatching { focus.requestFocus() } }
}

@Composable
private fun EpisodeRow(e: Item, onClick: () -> Unit) {
    var focused by remember { mutableStateOf(false) }
    val play = Media.plays[e.id]
    Row(
        Modifier.fillMaxWidth().onFocusChanged { focused = it.isFocused }.clickable(onClick = onClick)
            .background(if (focused) Color(0xFF2A2D35) else Color.Transparent)
            .padding(horizontal = 24.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text("${e.index ?: ""}", Modifier.width(40.dp), style = MaterialTheme.typography.titleMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Column(Modifier.weight(1f)) {
            Text(e.name, style = MaterialTheme.typography.bodyLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
            e.overview?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis) }
            if (play != null && play.resumable) LinearProgressIndicator(progress = { play.progress }, Modifier.fillMaxWidth(0.5f).padding(top = 4.dp))
        }
        e.durationMs?.let { Text(duration(it / 1000), color = MaterialTheme.colorScheme.onSurfaceVariant) }
        if (Downloads.state(e) == 1f) Icon(Icons.Filled.DownloadDone, tr(R.string.downloaded), Modifier.padding(start = 8.dp))
        if (play?.played == true) Icon(Icons.Filled.CheckCircle, tr(R.string.played), Modifier.padding(start = 8.dp), tint = MaterialTheme.colorScheme.primary)
    }
}

@Composable
private fun AlbumDetails(item: Item) {
    val context = LocalContext.current
    val tracks = Media.childrenOf(item.id)
    val focus = remember { FocusRequester() }
    LazyColumn(Modifier.fillMaxSize()) {
        item {
            Header(item) {
                FlowRow(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Button(onClick = { tracks.firstOrNull()?.let { PlayerActivity.play(context, it, 0, tracks) } }, Modifier.focusRing().focusRequester(focus)) {
                        Icon(Icons.Filled.PlayArrow, null)
                        Text(tr(R.string.play))
                    }
                    OutlinedButton(onClick = { val s = tracks.shuffled(); s.firstOrNull()?.let { PlayerActivity.play(context, it, 0, s) } }, Modifier.focusRing()) {
                        Icon(Icons.Filled.Shuffle, null)
                        Text(tr(R.string.shuffle))
                    }
                    DownloadButton(item)
                }
                val total = tracks.sumOf { it.durationMs ?: 0 } / 1000
                Text(tr(R.string.songs, tracks.size) + (if (total > 0) " · ${duration(total)}" else ""), Modifier.padding(top = 12.dp), color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
        items(tracks, key = { it.id }) { t ->
            EpisodeRow(t) { PlayerActivity.play(context, t, 0, tracks.dropWhile { it.id != t.id }) }
        }
    }
    LaunchedEffect(Unit) { runCatching { focus.requestFocus() } }
}

@Composable
fun DownloadsScreen(go: (Screen) -> Unit) {
    val list = Downloads.items()
    Column(Modifier.fillMaxSize()) {
        Text(tr(R.string.downloads), Modifier.padding(start = 24.dp, top = 20.dp, bottom = 8.dp), style = MaterialTheme.typography.headlineSmall)
        if (Downloads.error.isNotEmpty()) Text(Downloads.error, Modifier.padding(horizontal = 24.dp), color = MaterialTheme.colorScheme.error)
        if (list.isEmpty()) Text(
            tr(R.string.nothing_downloaded),
            Modifier.padding(24.dp),
        )
        LazyVerticalGrid(GridCells.Adaptive(CARD), contentPadding = PaddingValues(horizontal = 18.dp)) {
            items(list, key = { it.id }) { item ->
                Column {
                    Card(item) { open(item, go) }
                    val p = Downloads.progress[item.id] ?: 0f
                    if (p < 1f) LinearProgressIndicator(progress = { p }, Modifier.fillMaxWidth().padding(horizontal = 6.dp))
                }
            }
        }
    }
}

@Composable
fun SettingsScreen(letIn: () -> Unit) {
    val scope = rememberCoroutineScope()
    var state by remember { mutableStateOf(Media.stateLibrary) }
    var subtitles by remember { mutableStateOf(Media.subtitleLanguage?.let { if (it.isEmpty()) it else Media.language(it) }) }
    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(24.dp)) {
        item {
            Text(tr(R.string.settings), style = MaterialTheme.typography.headlineSmall)
            Spacer(Modifier.height(16.dp))
            Text(tr(R.string.libraries), style = MaterialTheme.typography.titleMedium)
            Text(tr(R.string.libraries_about), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        items(Media.libraries, key = { it.name }) { l ->
            Column(Modifier.padding(vertical = 4.dp)) {
                Text(if (l.writable) l.name else tr(R.string.read_only, l.name))
                // Review Focus 4: what it holds, and what vØrk storage hasn't sorted yet (shown nowhere until it has).
                val c = Media.counts[l.name]
                if (c != null) Text(
                    listOfNotNull(tr(R.string.n_items, c.sorted), tr(R.string.n_not_sorted, c.notSorted).takeIf { c.notSorted > 0 }).joinToString(" · "),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
        item {
            Button(onClick = letIn, Modifier.padding(top = 8.dp)) { Text(tr(R.string.choose_libraries)) }
            Spacer(Modifier.height(24.dp))
            Text(tr(R.string.state_title), style = MaterialTheme.typography.titleMedium)
            Text(
                tr(R.string.state_about),
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            ChoiceRow(tr(R.string.only_this_device), state == null) {
                state = null
                Media.stateLibrary = null
            }
        }
        items(Media.libraries.filter { it.writable }, key = { "state-" + it.name }) { l ->
            ChoiceRow(l.name, state == l.name) {
                state = l.name
                Media.stateLibrary = l.name
                Media.scope.launch { Media.syncPlays() }
            }
        }
        item {
            Spacer(Modifier.height(24.dp))
            Text(tr(R.string.subtitles), style = MaterialTheme.typography.titleMedium)
            Text(
                tr(R.string.subtitles_about),
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        item {
            val device = java.util.Locale.getDefault().language
            // Every language there's a name for, those of the libraries' subtitle files first among equals.
            val languages = remember {
                (java.util.Locale.getISOLanguages().toList() + Media.knownItems().flatMap { it.subtitles.mapNotNull { s -> s.language } })
                    .map { Media.language(it) }.distinct()
                    .map { it to java.util.Locale(it).displayLanguage.replaceFirstChar { c -> c.uppercase() } }
                    .filter { (code, name) -> name.isNotEmpty() && !name.equals(code, ignoreCase = true) }
                    .sortedBy { it.second.lowercase() }
            }
            val choices = listOf("" to tr(R.string.off), null to tr(R.string.device_language, java.util.Locale(device).displayLanguage)) + languages
            var open by remember { mutableStateOf(false) }
            Box(Modifier.padding(top = 8.dp)) {
                OutlinedButton(onClick = { open = true }, modifier = Modifier.focusRing()) {
                    Text(choices.firstOrNull { it.first == subtitles }?.second ?: subtitles.orEmpty())
                    Icon(Icons.Default.ArrowDropDown, contentDescription = null)
                }
                DropdownMenu(expanded = open, onDismissRequest = { open = false }, modifier = Modifier.heightIn(max = 420.dp)) {
                    choices.forEach { (code, name) ->
                        DropdownMenuItem(
                            text = { Text(name) },
                            onClick = {
                                subtitles = code
                                Media.subtitleLanguage = code
                                open = false
                            },
                            trailingIcon = if (code == subtitles) ({ Icon(Icons.Default.Check, contentDescription = null) }) else null,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun ChoiceRow(text: String, selected: Boolean, onClick: () -> Unit) {
    Row(Modifier.fillMaxWidth().clickable(onClick = onClick).padding(vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        RadioButton(selected = selected, onClick = onClick)
        Text(text)
    }
}

/** A file's size the way people say it: 700 MB, 4.2 GB. */
fun size(bytes: Long): String = when {
    bytes >= 1_000_000_000 -> "%.1f GB".format(bytes / 1e9)
    bytes >= 1_000_000 -> "%.0f MB".format(bytes / 1e6)
    else -> "%.0f KB".format(bytes / 1e3)
}

/** A ring around what the remote is on: a TV has no pointer, and a button's own focus shade is faint. */
fun Modifier.focusRing(): Modifier = composed {
    var focused by remember { mutableStateOf(false) }
    onFocusChanged { focused = it.hasFocus }
        .border(3.dp, if (focused) Color.White else Color.Transparent, CircleShape)
}
