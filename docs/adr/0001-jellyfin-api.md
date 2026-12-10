# ADR-0001: A vØrk media server that speaks the Jellyfin API

- **Status:** accepted
- **Date:** 2026-12-10

## Context
Films, series, music and audiobooks kept in vØrk storage should play on a TV, a phone and a computer, as they do with Jellyfin. Options weighed:

1. **Jellyfin itself** reading vØrk's FUSE folders. Works today, but its database holds what's known about the media and what was watched, apart from vØrk (vØrk storage ADR-0030: data outlives apps), and it needs FUSE.
2. **A vØrk plugin for Jellyfin** (as for Music Assistant): libraries synced in as `.strm`/`.nfo`, play state synced back. Still two sources of truth, and Jellyfin's server stays.
3. **Our own TV app.** Every client (TV, phone, web, desktop) would have to be written.
4. **Our own server that speaks the Jellyfin API** (chosen). Jellyfin's clients work unchanged; the server is a vØrk app and keeps nothing of its own.

## Decision
- vork-media is a vØrk storage app (its own token, read access to the media libraries, writes only its own keys) that serves the Jellyfin API.
- **All of the API, not only what clients were seen using.** Every operation in Jellyfin's OpenAPI description is routed and has a status in `compat/status.tsv`: done, stub (answers validly with nothing: no live TV tuners, no plugins), later or todo. Types and the operation table are generated from the description (`tools/gen.py`), so following a new Jellyfin version is a regeneration and a review of the diff.
- **What clients use but the description leaves out** goes into `spec/extra.json` by hand. The 12.4.0 description has no HLS operations, no WebSocket and none of the old `/Users/{userId}/Items…` routes, which Jellyfin Media Player 1.12 still uses.
- **Current versions only:** the newest stable Jellyfin API and current client releases. Old API versions aren't followed.
- **Jellyfin's ways where clients depend on them:** paths and query names matched without regard to case; IDs as 32 hex digits (a vØrk record ID is 16 bytes, so it is the item ID); nulls left out; times in 100 ns ticks.
- **Transcoding** with ffmpeg, on the GPU where there is one (VAAPI first; the TrueNAS has a Vega iGPU), else the CPU.
- Not "Jellyfin" in its name: it isn't the Jellyfin project's.

## Consequences
- Every Jellyfin client works with vØrk without being changed.
- The API is large (384 operations with the extras) and moves with each Jellyfin release; clients are tested one by one (`compat/seen/`).
- What Jellyfin's server did itself is ours to do: metadata from TMDB/TVDB, choosing between direct play and transcoding, HLS.
- vØrk storage changes that make this work well are separate decisions there: larger chunks for large files, sequential readahead at an even pace, per-library scopes for app tokens, state that changes often without keeping every version, a `ContentStatus` request, derived content with fewer copies.
