# ADR-0002: Our own player, reading straight from vØrk storage

- **Status:** accepted
- **Date:** 2026-12-11
- **Supersedes in part:** ADR-0001 (the server stays; it's no longer the way the user's own devices play)

## Context
ADR-0001 put a server between the libraries and Jellyfin's clients. Using it showed what that costs:

- **Two streams.** The server reads a file from wherever vØrk holds it, and the player reads it from the server. Where the library is held somewhere else (a friend's library, another house), the bytes cross the network twice.
- **The data can be anywhere.** A library a friend shares is held on the friend's nodes; the server would have to be near every library.
- **Transcoding is what a server is for,** and the user would rather not: a 4K film is watched where the library is kept, or downloaded first (the user, 2026-12-10).
- Getting Media3 (ExoPlayer) in Jellyfin's Android app to pick the right variant took most of a day; with an own app, what the player does is ours to decide.

## Decision
- **An own app** (`android/`, `org.vork.media`) for films, series, music and audiobooks, one APK for phones and Android TV (leanback launcher, a banner, every screen usable with a remote's D-pad).
- **It plays a file straight from the device's own vorkd** (`ReadRange` through vØrk storage's access service, as vØrk Music does). vorkd fetches what isn't on the device from the library's members and the file's holders, nearest first. No server is between: the bytes cross the network once.
- **Reading ahead in the app.** A player asks for a few kilobytes at a time; the app's data source asks vorkd for 1 MiB pieces and keeps up to 12 MiB of them on their way, each on its own connection, so a film from another node plays at the network's pace and not one round trip per piece.
- **No transcoding.** What the device can't play as it is (an old codec, a 4K stream over a slow link) is downloaded first: **Download** keeps a film, an episode, a series, an album or a book in the app's storage, with its subtitles, and it plays from there. A download continues where it stopped.
- **The catalog comes from the files** (`crates/vork-media-core`, shared with the server): `Title (Year)/Title.mkv`, `Series/Season N/Series - S01E02 - Name.mkv`, `Artist/Album/NN Title.flac`, audiobooks (`.m4b`, or audio under `Books/`), subtitles beside a video (`Film.et.srt`), posters from the folders' pictures (`poster.jpg`, `folder.jpg`, `fanart.jpg`, `<video>-poster.jpg`).
- **Play state is a record per item** (`type = media.play`, `media.item`, `media.position`, `media.duration`, `media.played`, `media.at`) in a library the user chooses in the app's settings, so their other devices continue where one stopped; the later one wins. Until one is chosen it's kept on the device only. It's written when playing pauses, stops or ends and every five minutes while playing, not every second: each write is a commit in that library's history.
- Music and audiobooks play in a media session service (on with the screen off, from the notification, the lock screen, a headset); a film plays full screen in its own player.

## Consequences
- Works the same whether a library is the user's or a friend's, at home or not.
- A device needs vØrk and vØrk storage installed (for Android TV that means their apps on TV too: a remote-friendly storage app and pairing shown as a QR code on the TV).
- No transcoding: a file the device can't decode doesn't play; a stream faster than the link stutters until it's downloaded.
- The server (ADR-0001) stays for Jellyfin's clients on devices without vØrk; it uses the same catalog.

## Later
- Posters and descriptions from a scraper (TMDB, TVDB), written as records.
- Asking vorkd to keep a file (a `Hold` for apps) instead of the app's own copy.
- Play state per person in a shared library.
