//! Answers to the Jellyfin API's operations, from the catalog and vØrk storage.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::Request;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use serde_json::{json, Value};
use vork_jellyfin::models::*;
use vork_jellyfin::operation::Matched;
use vork_jellyfin::{Guid, API_VERSION};

use crate::catalog::{Catalog, Item, Kind, ViewKind};
use crate::transcode::{self, Probe};
use crate::state::{now_ms, Played, Session};
use crate::App;

/// The operations answered here; the rest answer 501 (see `not_done`).
/// Checked against the operation table by a test.
#[cfg_attr(not(test), allow(dead_code))]
pub const HANDLED: &[&str] = &[
    "GetPublicSystemInfo", "GetSystemInfo", "GetPingSystem", "PostPingSystem", "GetEndpointInfo", "GetUtcTime",
    "GetPublicUsers", "GetUsers", "GetUserById", "GetCurrentUser", "AuthenticateUserByName", "ReportSessionEnded",
    "GetQuickConnectEnabled", "GetBrandingOptions", "GetBrandingCss", "GetDisplayPreferences", "UpdateDisplayPreferences",
    "GetUserViews", "GetItems", "GetItemsByUserIdLegacy", "GetItem", "GetItemByUserIdLegacy", "GetLatestMedia",
    "GetResumeItems", "GetNextUp", "GetEpisodes", "GetSeasons", "GetAncestors", "GetIntros", "GetIntrosLegacy",
    "GetThemeMedia", "GetQueryFilters", "GetQueryFiltersLegacy", "GetStudios", "GetGenres", "GetItemCollections",
    "GetRecommendedPrograms", "SyncPlayGetGroups", "GetRemoteImageProviders", "GetItemImageInfos", "GetLyrics",
    "GetPostedPlaybackInfo", "GetPlaybackInfo", "GetVideoStream", "GetVideoStreamByContainer", "HeadVideoStream",
    "HeadVideoStreamByContainer", "GetAudioStream", "GetAudioStreamByContainer", "HeadAudioStream",
    "HeadAudioStreamByContainer", "GetUniversalAudioStream", "HeadUniversalAudioStream", "GetDownload", "GetFile",
    "GetSubtitle", "GetSubtitleWithTicks", "GetBitrateTestBytes", "PostFullCapabilities", "PostCapabilities",
    "ReportPlaybackStart", "ReportPlaybackProgress", "ReportPlaybackStopped", "PingPlaybackSession",
    "MarkFavoriteItem", "UnmarkFavoriteItem",
    "MarkFavoriteItemLegacy", "UnmarkFavoriteItemLegacy", "MarkPlayedItem", "MarkUnplayedItem", "GetItemUserData",
    "StopEncodingProcess", "WebSocket", "GetMasterHlsVideoPlaylist", "HeadMasterHlsVideoPlaylist",
    "GetVariantHlsVideoPlaylist", "GetHlsVideoSegment", "GetItemSegments",
];

/// Image operations answer 404 until items have images.
fn is_image(m: &Matched) -> bool {
    m.op.tag == "Image" && (m.op.method == "GET" || m.op.method == "HEAD")
}

pub async fn answer(app: Arc<App>, m: Matched, req: Request) -> Response {
    let q = Query::of(&req);
    let headers = req.headers().clone();
    let raw_query = req.uri().query().unwrap_or("").to_string();
    let tok = token(&headers, &q);
    let internal = tok.as_deref() == Some(app.internal.as_str());
    let session = tok.and_then(|t| app.state.session(&t).map(|s| (t, s)));
    if m.op.auth && session.is_none() && !internal && !is_image(&m) && m.op.id != "WebSocket" {
        return status(StatusCode::UNAUTHORIZED, "sign in first");
    }
    let cat = app.catalog.read().unwrap().clone();
    let id = |name: &str| m.path.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).and_then(|(_, v)| v.parse::<Guid>().ok());
    let item_id = id("itemId").or_else(|| id("routeItemId")).or_else(|| id("id"));
    match m.op.id {
        "GetPublicSystemInfo" => json_of(&public_info(&app, &headers)),
        "GetSystemInfo" => json_of(&system_info(&app, &headers)),
        "GetPingSystem" | "PostPingSystem" => json_of(&"Jellyfin Server"),
        "GetEndpointInfo" => json_of(&json!({ "IsLocal": false, "IsInNetwork": true })),
        "GetUtcTime" => {
            let t = iso(now_ms());
            json_of(&UtcTimeResponse { request_reception_time: t.clone(), response_transmission_time: t })
        }
        "GetPublicUsers" => json_of(&vec![user_dto(&app, false)]),
        "GetUsers" => json_of(&vec![user_dto(&app, true)]),
        "GetUserById" | "GetCurrentUser" => json_of(&user_dto(&app, true)),
        "AuthenticateUserByName" => sign_in(&app, &headers, req).await,
        "ReportSessionEnded" => {
            if let Some((t, _)) = session {
                app.state.end_token(&t);
            }
            no_content()
        }
        "GetQuickConnectEnabled" => json_of(&false),
        "GetBrandingOptions" => json_of(&BrandingOptionsDto::default()),
        "GetBrandingCss" => text("", "text/css"),
        "GetDisplayPreferences" => {
            let key = m.path.values().next().cloned().unwrap_or_default();
            let client = q.get("client").unwrap_or_default();
            match app.state.display(&format!("{key}/{client}")) {
                Some(v) => json_of(&v),
                None => json_of(&DisplayPreferencesDto {
                    id: Some(key),
                    client: Some(client),
                    sort_by: Some("SortName".into()),
                    primary_image_height: 250,
                    primary_image_width: 250,
                    remember_sorting: true,
                    show_backdrop: true,
                    show_sidebar: true,
                    ..Default::default()
                }),
            }
        }
        "UpdateDisplayPreferences" => {
            let key = m.path.values().next().cloned().unwrap_or_default();
            let client = q.get("client").unwrap_or_default();
            if let Ok(v) = body_json(req).await {
                app.state.set_display(&format!("{key}/{client}"), v);
            }
            no_content()
        }
        "GetUserViews" => {
            let items: Vec<_> = cat.views.iter().filter_map(|v| cat.items.get(v)).map(|it| dto(&app, &cat, it, false)).collect();
            json_of(&result(items, 0, None))
        }
        "GetItems" | "GetItemsByUserIdLegacy" => json_of(&items(&app, &cat, &q)),
        "GetItem" | "GetItemByUserIdLegacy" => match item_id.and_then(|i| cat.items.get(&i)) {
            Some(it) => json_of(&dto(&app, &cat, it, true)),
            None => status(StatusCode::NOT_FOUND, "no such item"),
        },
        "GetLatestMedia" => json_of(&latest(&app, &cat, &q)),
        "GetResumeItems" => json_of(&resume(&app, &cat, &q)),
        "GetNextUp" => json_of(&next_up(&app, &cat, &q)),
        "GetEpisodes" => {
            let series = id("seriesId");
            let season = q.guid("seasonId");
            let season_no = q.int("season");
            let mut eps: Vec<&Item> = cat
                .items
                .values()
                .filter(|it| it.kind == Kind::Episode && it.series.as_ref().map(|s| s.0) == series)
                .filter(|it| season.is_none() || it.season.as_ref().map(|s| s.0) == season)
                .filter(|it| season_no.is_none() || it.parent_index == season_no)
                .collect();
            eps.sort_by(|a, b| a.sort_name.cmp(&b.sort_name));
            let list = eps.into_iter().map(|it| dto(&app, &cat, it, q.has_field("MediaSources"))).collect();
            json_of(&page(list, &q))
        }
        "GetSeasons" => {
            let series = id("seriesId");
            let mut seasons: Vec<&Item> = series
                .and_then(|s| cat.items.get(&s))
                .map(|s| s.children.iter().filter_map(|c| cat.items.get(c)).collect())
                .unwrap_or_default();
            seasons.sort_by(|a, b| a.sort_name.cmp(&b.sort_name));
            json_of(&result(seasons.into_iter().map(|it| dto(&app, &cat, it, false)).collect(), 0, None))
        }
        "GetAncestors" => {
            let list: Vec<_> = item_id.map(|i| cat.ancestors(i)).unwrap_or_default().iter().filter_map(|a| cat.items.get(a)).map(|it| dto(&app, &cat, it, false)).collect();
            json_of(&list)
        }
        "GetThemeMedia" => {
            let owner = item_id.unwrap_or_default();
            let empty = ThemeMediaResult { owner_id: owner, ..Default::default() };
            json_of(&AllThemeMediaResult {
                theme_videos_result: Some(empty.clone()),
                theme_songs_result: Some(empty.clone()),
                soundtrack_songs_result: Some(empty),
            })
        }
        "GetQueryFiltersLegacy" => {
            let mut years: Vec<i32> = cat.items.values().filter_map(|i| i.year).collect();
            years.sort_unstable();
            years.dedup();
            json_of(&json!({ "Genres": [], "Tags": [], "OfficialRatings": [], "Years": years }))
        }
        "GetQueryFilters" => json_of(&json!({ "Genres": [], "Tags": [] })),
        "GetIntros" | "GetIntrosLegacy" | "GetStudios" | "GetGenres" | "GetRecommendedPrograms" => json_of(&result(Vec::new(), 0, None)),
        "GetItemCollections" | "SyncPlayGetGroups" | "GetRemoteImageProviders" | "GetItemImageInfos" => json_of(&Vec::<Value>::new()),
        "GetLyrics" => status(StatusCode::NOT_FOUND, "no lyrics"),
        "GetItemSegments" => json_of(&json!({ "Items": [], "TotalRecordCount": 0, "StartIndex": 0 })),
        "GetPostedPlaybackInfo" | "GetPlaybackInfo" => match item_id.and_then(|i| cat.items.get(&i)) {
            Some(it) if it.file.is_some() => {
                let mut sid = [0u8; 16];
                let _ = getrandom::fill(&mut sid);
                let sid = Guid(sid).to_string();
                let body = if m.op.method == "POST" { body_json(req).await.unwrap_or(Value::Null) } else { Value::Null };
                // The last request kept, to see what clients ask for.
                let _ = std::fs::write(app.config.data.join("last-playbackinfo.json"), serde_json::to_vec_pretty(&body).unwrap_or_default());
                let probe = if matches!(it.kind, Kind::Movie | Kind::Episode | Kind::Video) { app.transcoder.probe(&app, it).await } else { None };
                let play = Play {
                    body: &body,
                    max_bitrate: q.get("MaxStreamingBitrate").and_then(|b| b.parse().ok()),
                    audio: q.int("AudioStreamIndex"),
                    session: &sid,
                    token: session.as_ref().map(|(t, _)| t.as_str()).unwrap_or(""),
                };
                json_of(&PlaybackInfoResponse {
                    media_sources: vec![media_source(&app, it, probe.as_deref(), Some(&play))],
                    play_session_id: Some(sid.clone()),
                    error_code: None,
                })
            }
            _ => status(StatusCode::NOT_FOUND, "no such item"),
        },
        "GetVideoStream" | "GetVideoStreamByContainer" | "HeadVideoStream" | "HeadVideoStreamByContainer" | "GetAudioStream"
        | "GetAudioStreamByContainer" | "HeadAudioStream" | "HeadAudioStreamByContainer" | "GetUniversalAudioStream"
        | "HeadUniversalAudioStream" | "GetDownload" | "GetFile" => match item_id.and_then(|i| cat.items.get(&i)).and_then(|it| it.file.clone()) {
            Some(f) => stream_file(&app, &f, &headers, m.op.method == "HEAD").await,
            None => status(StatusCode::NOT_FOUND, "no such item"),
        },
        "GetSubtitle" | "GetSubtitleWithTicks" => {
            let index = m.path.iter().find(|(k, _)| k.eq_ignore_ascii_case("routeIndex") || k.eq_ignore_ascii_case("index")).and_then(|(_, v)| v.parse::<i32>().ok());
            let format = m.path.iter().find(|(k, _)| k.to_lowercase().ends_with("format")).map(|(_, v)| v.to_lowercase()).unwrap_or_default();
            let sub = item_id.and_then(|i| cat.items.get(&i)).and_then(|it| index.and_then(|n| it.subtitles.get((n - SUBTITLE_INDEX) as usize)));
            match sub {
                Some(s) => subtitle(&app, s, &format).await,
                None => status(StatusCode::NOT_FOUND, "no such subtitle"),
            }
        }
        "GetBitrateTestBytes" => {
            let size = q.int("size").unwrap_or(102_400).clamp(1, 100_000_000) as usize;
            let mut r = Response::new(Body::from(vec![0u8; size]));
            r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
            r
        }
        "GetMasterHlsVideoPlaylist" | "HeadMasterHlsVideoPlaylist" | "GetVariantHlsVideoPlaylist" | "GetHlsVideoSegment" => {
            match item_id.and_then(|i| cat.items.get(&i)) {
                Some(it) if it.file.is_some() => hls(&app, it, &m, &q, &raw_query).await,
                _ => status(StatusCode::NOT_FOUND, "no such item"),
            }
        }
        "StopEncodingProcess" => {
            app.transcoder.stop(q.get("PlaySessionId").as_deref()).await;
            no_content()
        }
        "PostFullCapabilities" | "PostCapabilities" | "PingPlaybackSession" => no_content(),
        "ReportPlaybackStart" | "ReportPlaybackProgress" | "ReportPlaybackStopped" => {
            let body = body_json(req).await.unwrap_or(Value::Null);
            if m.op.id == "ReportPlaybackStopped" {
                if let Some(sid) = get_ci(&body, "PlaySessionId").and_then(|v| v.as_str()) {
                    app.transcoder.stop(Some(sid)).await;
                }
            }
            let item = get_ci(&body, "ItemId").and_then(|v| v.as_str()).and_then(|s| s.parse().ok());
            let pos = get_ci(&body, "PositionTicks").and_then(|v| v.as_i64());
            if let Some(i) = item {
                playback(&app, &cat, i, pos, m.op.id == "ReportPlaybackStopped");
            }
            no_content()
        }
        "MarkFavoriteItem" | "MarkFavoriteItemLegacy" | "UnmarkFavoriteItem" | "UnmarkFavoriteItemLegacy" => match item_id {
            Some(i) => {
                let on = m.op.id.starts_with("Mark");
                let p = app.state.update(i, true, |p| p.favorite = on);
                json_of(&user_data(&cat, i, &p))
            }
            None => status(StatusCode::NOT_FOUND, "no such item"),
        },
        "MarkPlayedItem" | "MarkUnplayedItem" => match item_id {
            Some(i) => {
                let played = m.op.id == "MarkPlayedItem";
                // A folder (series, season, album): every item in it.
                for d in std::iter::once(i).chain(cat.descendants(i)) {
                    if cat.items.get(&d).is_some_and(|it| it.file.is_some()) {
                        app.state.update(d, true, |p| {
                            p.played = played;
                            p.position_ticks = 0;
                            if played {
                                p.play_count = p.play_count.max(1);
                                p.last_played_ms = Some(now_ms());
                            }
                        });
                    }
                }
                json_of(&user_data(&cat, i, &app.state.played(i)))
            }
            None => status(StatusCode::NOT_FOUND, "no such item"),
        },
        "GetItemUserData" => match item_id {
            Some(i) => json_of(&user_data(&cat, i, &app.state.played(i))),
            None => status(StatusCode::NOT_FOUND, "no such item"),
        },
        "WebSocket" => crate::socket::upgrade(app.clone(), session.is_some(), req).await,
        _ if is_image(&m) => status(StatusCode::NOT_FOUND, "no image"),
        _ => not_done(&m),
    }
}

/// External subtitles' stream indexes start here, clear of a file's own
/// streams (not probed yet).
const SUBTITLE_INDEX: i32 = 100;

// ---------------------------------------------------------------- the user

fn user_id(app: &App) -> Guid {
    crate::catalog::made_id("user", &app.config.user)
}

fn user_dto(app: &App, full: bool) -> UserDto {
    let mut u = UserDto {
        name: Some(app.config.user.clone()),
        server_id: Some(app.config.id.to_string()),
        server_name: Some(app.config.name.clone()),
        id: user_id(app),
        has_password: Some(app.config.password.is_some()),
        has_configured_password: Some(app.config.password.is_some()),
        has_configured_easy_password: Some(false),
        enable_auto_login: Some(false),
        ..Default::default()
    };
    if full {
        u.last_login_date = Some(iso(now_ms()));
        u.last_activity_date = Some(iso(now_ms()));
        u.configuration = Some(UserConfiguration {
            play_default_audio_track: true,
            subtitle_mode: SubtitlePlaybackMode::Default,
            remember_audio_selections: true,
            remember_subtitle_selections: true,
            enable_next_episode_auto_play: true,
            hide_played_in_latest: true,
            ..Default::default()
        });
        u.policy = Some(UserPolicy {
            is_administrator: true,
            enable_user_preference_access: true,
            enable_remote_access: true,
            enable_media_playback: true,
            enable_audio_playback_transcoding: true,
            enable_video_playback_transcoding: true,
            enable_playback_remuxing: true,
            enable_content_downloading: true,
            enable_all_devices: true,
            enable_all_channels: true,
            enable_all_folders: true,
            enable_collection_management: false,
            login_attempts_before_lockout: -1,
            authentication_provider_id: "vork-media".into(),
            password_reset_provider_id: "vork-media".into(),
            sync_play_access: SyncPlayUserAccessType::None,
            ..Default::default()
        });
    }
    u
}

/// `MediaBrowser Client="…", Device="…", DeviceId="…", Version="…", Token="…"`
fn auth_fields(headers: &HeaderMap) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for h in ["authorization", "x-emby-authorization"] {
        if let Some(v) = headers.get(h).and_then(|v| v.to_str().ok()) {
            let v = v.trim_start_matches("MediaBrowser").trim_start_matches("Emby").trim();
            for part in v.split(',') {
                if let Some((k, val)) = part.split_once('=') {
                    let val = val.trim().trim_matches('"');
                    let val = percent_decode(val);
                    out.insert(k.trim().to_lowercase(), val);
                }
            }
        }
    }
    out
}

fn token(headers: &HeaderMap, q: &Query) -> Option<String> {
    auth_fields(headers)
        .get("token")
        .cloned()
        .or_else(|| ["x-emby-token", "x-mediabrowser-token"].iter().find_map(|h| headers.get(*h).and_then(|v| v.to_str().ok()).map(str::to_string)))
        .or_else(|| q.get("api_key"))
        .or_else(|| q.get("ApiKey"))
        .filter(|t| !t.is_empty())
}

async fn sign_in(app: &App, headers: &HeaderMap, req: Request) -> Response {
    let body = body_json(req).await.unwrap_or(Value::Null);
    let name = get_ci(&body, "Username").and_then(|v| v.as_str()).unwrap_or("");
    let pw = get_ci(&body, "Pw").and_then(|v| v.as_str()).unwrap_or("");
    let ok_name = name.eq_ignore_ascii_case(&app.config.user);
    let ok_pw = match &app.config.password {
        Some(p) => p == pw,
        None => true,
    };
    if !ok_name || !ok_pw {
        return status(StatusCode::UNAUTHORIZED, "wrong name or password");
    }
    let f = auth_fields(headers);
    let session = Session {
        device_id: f.get("deviceid").cloned().unwrap_or_default(),
        device_name: f.get("device").cloned().unwrap_or_default(),
        client: f.get("client").cloned().unwrap_or_default(),
        version: f.get("version").cloned().unwrap_or_default(),
        last_ms: now_ms(),
    };
    let token = app.state.new_token(session.clone());
    let now = iso(now_ms());
    json_of(&AuthenticationResult {
        user: Some(user_dto(app, true)),
        session_info: Some(SessionInfoDto {
            id: Some(token.clone()),
            user_id: user_id(app),
            user_name: Some(app.config.user.clone()),
            client: Some(session.client),
            device_id: Some(session.device_id),
            device_name: Some(session.device_name),
            application_version: Some(session.version),
            server_id: Some(app.config.id.to_string()),
            last_activity_date: now.clone(),
            last_playback_check_in: now,
            is_active: true,
            supports_media_control: false,
            supports_remote_control: false,
            playable_media_types: vec![MediaType::Video, MediaType::Audio],
            ..Default::default()
        }),
        access_token: Some(token),
        server_id: Some(app.config.id.to_string()),
    })
}

// ------------------------------------------------------------- the server

fn public_info(app: &App, headers: &HeaderMap) -> PublicSystemInfo {
    PublicSystemInfo {
        local_address: Some(crate::local_address(app, headers)),
        server_name: Some(app.config.name.clone()),
        version: Some(API_VERSION.into()),
        product_name: Some("Jellyfin Server".into()),
        operating_system: Some(String::new()),
        id: Some(app.config.id.to_string()),
        startup_wizard_completed: Some(true),
    }
}

fn system_info(app: &App, headers: &HeaderMap) -> SystemInfo {
    SystemInfo {
        local_address: Some(crate::local_address(app, headers)),
        server_name: Some(app.config.name.clone()),
        version: Some(API_VERSION.into()),
        product_name: Some("Jellyfin Server".into()),
        operating_system: Some(String::new()),
        id: Some(app.config.id.to_string()),
        startup_wizard_completed: Some(true),
        supports_library_monitor: true,
        web_socket_port_number: app.config.listen.port() as i32,
        cast_receiver_applications: Some(Vec::new()),
        ..Default::default()
    }
}

// ----------------------------------------------------------------- items

fn kind_name(k: Kind) -> BaseItemKind {
    match k {
        Kind::View(_) => BaseItemKind::CollectionFolder,
        Kind::Movie => BaseItemKind::Movie,
        Kind::Series => BaseItemKind::Series,
        Kind::Season => BaseItemKind::Season,
        Kind::Episode => BaseItemKind::Episode,
        Kind::MusicArtist => BaseItemKind::MusicArtist,
        Kind::MusicAlbum => BaseItemKind::MusicAlbum,
        Kind::Audio => BaseItemKind::Audio,
        Kind::AudioBook => BaseItemKind::AudioBook,
        Kind::Video => BaseItemKind::Video,
    }
}

fn type_name(k: Kind) -> &'static str {
    match k {
        Kind::View(_) => "CollectionFolder",
        Kind::Movie => "Movie",
        Kind::Series => "Series",
        Kind::Season => "Season",
        Kind::Episode => "Episode",
        Kind::MusicArtist => "MusicArtist",
        Kind::MusicAlbum => "MusicAlbum",
        Kind::Audio => "Audio",
        Kind::AudioBook => "AudioBook",
        Kind::Video => "Video",
    }
}

fn media_type(k: Kind) -> MediaType {
    match k {
        Kind::Movie | Kind::Episode | Kind::Video => MediaType::Video,
        Kind::Audio | Kind::AudioBook => MediaType::Audio,
        _ => MediaType::Unknown,
    }
}

fn user_data(cat: &Catalog, id: Guid, p: &Played) -> UserItemDataDto {
    let ticks = cat.items.get(&id).and_then(|i| i.run_time_ticks);
    UserItemDataDto {
        playback_position_ticks: p.position_ticks,
        play_count: p.play_count,
        is_favorite: p.favorite,
        played: p.played,
        played_percentage: match ticks {
            Some(t) if t > 0 && p.position_ticks > 0 => Some(p.position_ticks as f64 * 100.0 / t as f64),
            _ => None,
        },
        last_played_date: p.last_played_ms.map(iso),
        key: id.to_string(),
        item_id: id,
        ..Default::default()
    }
}

fn dto(app: &App, cat: &Catalog, it: &Item, full: bool) -> BaseItemDto {
    let played = app.state.played(it.id);
    let mut ud = user_data(cat, it.id, &played);
    let is_folder = it.file.is_none();
    let mut d = BaseItemDto {
        name: Some(it.name.clone()),
        server_id: Some(app.config.id.to_string()),
        id: it.id,
        etag: Some(it.id.to_string()[..16].to_string()),
        sort_name: Some(it.sort_name.clone()),
        r#type: kind_name(it.kind),
        is_folder: Some(is_folder),
        parent_id: it.parent,
        production_year: it.year,
        index_number: it.index,
        parent_index_number: it.parent_index,
        run_time_ticks: it.run_time_ticks,
        media_type: media_type(it.kind),
        location_type: Some(LocationType::FileSystem),
        can_delete: Some(false),
        can_download: Some(it.file.is_some()),
        play_access: Some(PlayAccess::Full),
        image_tags: Some(BTreeMap::new()),
        backdrop_image_tags: Some(Vec::new()),
        provider_ids: Some(BTreeMap::new()),
        genres: Some(Vec::new()),
        tags: Some(Vec::new()),
        people: Some(Vec::new()),
        studios: Some(Vec::new()),
        external_urls: Some(Vec::new()),
        remote_trailers: Some(Vec::new()),
        local_trailer_count: Some(0),
        enable_media_source_display: Some(true),
        ..Default::default()
    };
    if let Kind::View(v) = it.kind {
        d.collection_type = Some(match v {
            ViewKind::Movies => CollectionType::Movies,
            ViewKind::Shows => CollectionType::Tvshows,
            ViewKind::Music => CollectionType::Music,
            ViewKind::Books => CollectionType::Books,
            ViewKind::HomeVideos => CollectionType::Homevideos,
        });
        d.display_preferences_id = Some(it.id.to_string());
    }
    if let Some((id, name)) = &it.series {
        d.series_id = Some(*id);
        d.series_name = Some(name.clone());
    }
    if let Some((id, name)) = &it.season {
        d.season_id = Some(*id);
        d.season_name = Some(name.clone());
    }
    if let Some((id, name)) = &it.album {
        d.album_id = Some(*id);
        d.album = Some(name.clone());
    }
    if let Some((id, name)) = &it.artist {
        let pair = NameGuidPair { name: Some(name.clone()), id: *id };
        d.artists = Some(vec![name.clone()]);
        d.artist_items = Some(vec![pair.clone()]);
        d.album_artist = Some(name.clone());
        d.album_artists = Some(vec![pair]);
    }
    if is_folder {
        let files: Vec<Guid> = cat.descendants(it.id).into_iter().filter(|c| cat.items.get(c).is_some_and(|i| i.file.is_some())).collect();
        let unplayed = files.iter().filter(|f| !app.state.played(**f).played).count() as i32;
        d.child_count = Some(it.children.len() as i32);
        d.recursive_item_count = Some(files.len() as i32);
        ud.unplayed_item_count = Some(unplayed);
        ud.played = !files.is_empty() && unplayed == 0;
    }
    if let Some(f) = &it.file {
        d.container = Some(f.container.clone());
        d.path = Some(f.path.clone());
        d.has_subtitles = Some(!it.subtitles.is_empty());
        d.media_source_count = Some(1);
        if matches!(it.kind, Kind::Movie | Kind::Episode | Kind::Video) {
            d.video_type = Some(VideoType::VideoFile);
        }
        if full {
            let probe = it.file.as_ref().and_then(|f| app.transcoder.cached(&f.cap));
            let ms = media_source(app, it, probe.as_deref(), None);
            d.media_streams = ms.media_streams.clone();
            d.media_sources = Some(vec![ms]);
            d.chapters = Some(Vec::new());
        }
    }
    d.user_data = Some(ud);
    d
}

/// A client's PlaybackInfo request, for deciding how it plays a file.
pub struct Play<'a> {
    pub body: &'a Value,
    pub max_bitrate: Option<u64>,
    pub audio: Option<i32>,
    pub session: &'a str,
    pub token: &'a str,
}

fn probe_streams(p: &Probe) -> Vec<MediaStream> {
    let mut out = Vec::new();
    if let Some(v) = &p.video {
        let title = format!("{} {}", if v.height >= 2000 { "4K".to_string() } else { format!("{}p", v.height) }, v.codec.to_uppercase());
        out.push(MediaStream {
            r#type: MediaStreamType::Video,
            index: v.index,
            codec: Some(v.codec.clone()),
            profile: v.profile.clone(),
            level: v.level.map(f64::from),
            width: Some(v.width),
            height: Some(v.height),
            bit_depth: v.bit_depth,
            pixel_format: v.pix_fmt.clone(),
            average_frame_rate: v.frame_rate,
            real_frame_rate: v.frame_rate,
            bit_rate: v.bitrate.map(|b| b as i32),
            display_title: Some(title),
            is_default: true,
            is_avc: Some(v.codec == "h264"),
            aspect_ratio: v.aspect.clone(),
            ref_frames: v.ref_frames,
            video_range: match v.transfer.as_deref() {
                Some("smpte2084") | Some("arib-std-b67") => VideoRange::HDR,
                _ => VideoRange::SDR,
            },
            video_range_type: match v.transfer.as_deref() {
                Some("smpte2084") => VideoRangeType::HDR10,
                Some("arib-std-b67") => VideoRangeType::HLG,
                _ => VideoRangeType::SDR,
            },
            ..Default::default()
        });
    }
    for a in &p.audio {
        let lang = a.language.clone();
        let mut title = lang.as_deref().unwrap_or("Und").to_uppercase();
        title.push_str(&format!(" {}", a.codec.to_uppercase()));
        if let Some(c) = a.channels {
            title.push_str(match c {
                1 => " Mono",
                2 => " Stereo",
                6 => " 5.1",
                8 => " 7.1",
                _ => "",
            });
        }
        out.push(MediaStream {
            r#type: MediaStreamType::Audio,
            index: a.index,
            codec: Some(a.codec.clone()),
            language: lang,
            title: a.title.clone(),
            channels: a.channels,
            channel_layout: a.layout.clone(),
            sample_rate: a.sample_rate,
            bit_rate: a.bitrate.map(|b| b as i32),
            is_default: a.default,
            display_title: Some(title),
            ..Default::default()
        });
    }
    out
}

fn media_source(app: &App, it: &Item, probe: Option<&Probe>, play: Option<&Play>) -> MediaSourceInfo {
    let f = it.file.as_ref().expect("a file item");
    let mut streams: Vec<MediaStream> = probe.map(probe_streams).unwrap_or_default();
    let subtitles: Vec<MediaStream> = it
        .subtitles
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let index = SUBTITLE_INDEX + i as i32;
            let codec = if s.file.container == "srt" { "subrip".to_string() } else { s.file.container.clone() };
            let lang = s.language.clone();
            MediaStream {
                codec: Some(codec),
                language: lang.clone(),
                display_title: Some(format!("{} ({})", lang.as_deref().unwrap_or("Und").to_uppercase(), s.file.container.to_uppercase())),
                title: lang.clone(),
                r#type: MediaStreamType::Subtitle,
                index,
                is_external: true,
                is_forced: s.forced,
                is_hearing_impaired: s.hearing_impaired,
                is_text_subtitle_stream: true,
                supports_external_stream: true,
                delivery_method: Some(SubtitleDeliveryMethod::External),
                delivery_url: Some(format!("/Videos/{}/{}/Subtitles/{index}/0/Stream.{}", it.id, it.id, s.file.container)),
                is_external_url: Some(false),
                path: Some(s.file.path.clone()),
                ..Default::default()
            }
        })
        .collect();
    streams.extend(subtitles);
    let bitrate = match it.run_time_ticks {
        Some(t) if t > 0 => Some(((f.size as f64 * 8.0) / (t as f64 / 10_000_000.0)) as i32),
        _ => None,
    };
    let bitrate = probe.and_then(|p| p.bitrate).map(|b| b as i32).or(bitrate);
    let decision = match (probe, play) {
        (Some(p), Some(play)) if p.video.is_some() => Some(transcode::decide(p, &f.container, play.body, play.max_bitrate, play.audio)),
        _ => None,
    };
    let mut ms = MediaSourceInfo {
        protocol: MediaProtocol::File,
        id: Some(it.id.to_string()),
        path: Some(f.path.clone()),
        r#type: MediaSourceType::Default,
        container: Some(f.container.clone()),
        size: Some(f.size as i64),
        name: Some(it.name.clone()),
        is_remote: false,
        e_tag: Some(it.id.to_string()),
        run_time_ticks: it.run_time_ticks,
        supports_transcoding: false,
        supports_direct_stream: true,
        supports_direct_play: true,
        supports_probing: true,
        media_streams: Some(streams),
        media_attachments: Some(Vec::new()),
        formats: Some(Vec::new()),
        bitrate,
        required_http_headers: Some(BTreeMap::new()),
        transcoding_sub_protocol: MediaStreamProtocol::Http,
        video_type: if matches!(it.kind, Kind::Movie | Kind::Episode | Kind::Video) { Some(VideoType::VideoFile) } else { None },
        ..Default::default()
    };
    if let Some(p) = probe {
        ms.supports_transcoding = p.video.is_some();
        ms.default_audio_stream_index = p.default_audio().map(|a| a.index);
    }
    if let (Some(d), Some(p), Some(play)) = (&decision, probe, play) {
        ms.default_audio_stream_index = d.audio.or(ms.default_audio_stream_index);
        if !d.direct {
            let params = transcode::Params::for_limit(it.id, p, d.max_bitrate, d.audio, d.hevc);
            ms.supports_direct_play = false;
            ms.supports_direct_stream = false;
            ms.transcoding_sub_protocol = MediaStreamProtocol::Hls;
            ms.transcoding_container = Some("ts".into());
            ms.transcoding_url = Some(format!(
                "/videos/{id}/master.m3u8?MediaSourceId={id}&PlaySessionId={sid}&api_key={tok}&VideoCodec={codec}&AudioCodec=aac&VideoBitrate={vb}&AudioBitrate={ab}&MaxHeight={h}{audio}&SegmentContainer=ts&TranscodeReasons={reasons}",
                id = it.id,
                sid = play.session,
                tok = play.token,
                vb = params.video_bitrate,
                codec = params.codec(),
                ab = transcode::AUDIO_BITRATE,
                h = params.height,
                audio = d.audio.map(|a| format!("&AudioStreamIndex={a}")).unwrap_or_default(),
                reasons = d.reasons.join(","),
            ));
            eprintln!("play {}: transcode to {} {}p ({})", it.name, params.codec(), params.height, d.reasons.join(","));
        }
    }
    let _ = app;
    ms
}

/// HLS of a transcode: the master and video playlists, and segments.
async fn hls(app: &Arc<App>, it: &Item, m: &Matched, q: &Query, raw_query: &str) -> Response {
    let Some(probe) = app.transcoder.probe(app, it).await else {
        return status(StatusCode::INTERNAL_SERVER_ERROR, "the file could not be read");
    };
    let get = |k: &str| q.get(k);
    let params = transcode::Params::from_query(it.id, &get).unwrap_or_else(|| {
        let max = q.get("MaxStreamingBitrate").or_else(|| q.get("VideoBitrate")).and_then(|b| b.parse().ok()).unwrap_or(u64::MAX);
        let hevc = q.get("VideoCodec").is_some_and(|c| c.to_ascii_lowercase().starts_with("hevc"));
        transcode::Params::for_limit(it.id, &probe, max, q.int("AudioStreamIndex"), hevc)
    });
    const M3U8: &str = "application/vnd.apple.mpegurl";
    match m.op.id {
        "GetMasterHlsVideoPlaylist" | "HeadMasterHlsVideoPlaylist" => {
            let variants = transcode::Params::ladder(&params, &probe);
            cors_text(transcode::master_playlist(&variants, &probe, raw_query), M3U8)
        }
        "GetVariantHlsVideoPlaylist" => {
            let duration = if probe.duration > 0.0 { probe.duration } else { it.run_time_ticks.unwrap_or(0) as f64 / 10_000_000.0 };
            cors_text(transcode::variant_playlist(duration, raw_query), M3U8)
        }
        _ => {
            let n = m.path.iter().find(|(k, _)| k.eq_ignore_ascii_case("segmentId")).and_then(|(_, v)| v.parse::<i64>().ok());
            let Some(n) = n else {
                return status(StatusCode::BAD_REQUEST, "no segment number");
            };
            let session = q.get("PlaySessionId").or_else(|| q.get("DeviceId")).unwrap_or_else(|| "default".into());
            match app.transcoder.segment(app, &probe, &session, params, n).await {
                Ok(path) => match tokio::fs::read(&path).await {
                    Ok(bytes) => {
                        let mut r = Response::new(Body::from(bytes));
                        r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("video/mp2t"));
                        r
                    }
                    Err(e) => status(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
                },
                Err(e) => {
                    eprintln!("segment {n} of {}: {e}", it.name);
                    status(StatusCode::INTERNAL_SERVER_ERROR, &e)
                }
            }
        }
    }
}

fn cors_text(s: String, ct: &'static str) -> Response {
    text(&s, ct)
}

fn result(items: Vec<BaseItemDto>, start: i32, total: Option<i32>) -> BaseItemDtoQueryResult {
    let total = total.unwrap_or(items.len() as i32);
    BaseItemDtoQueryResult { items, total_record_count: total, start_index: start }
}

fn page(mut items: Vec<BaseItemDto>, q: &Query) -> BaseItemDtoQueryResult {
    let total = items.len() as i32;
    let start = q.int("startIndex").unwrap_or(0).max(0) as usize;
    items = items.into_iter().skip(start).collect();
    if let Some(l) = q.int("limit") {
        items.truncate(l.max(0) as usize);
    }
    result(items, start as i32, Some(total))
}

/// `GetItems`: the folder's (or everything's) items, filtered, sorted, paged.
fn items(app: &App, cat: &Catalog, q: &Query) -> BaseItemDtoQueryResult {
    let recursive = q.bool("recursive").unwrap_or(false);
    let mut ids: Vec<Guid> = if let Some(list) = q.list("ids") {
        list.iter().filter_map(|s| s.parse().ok()).collect()
    } else if let Some(p) = q.guid("parentId") {
        if recursive { cat.descendants(p) } else { cat.items.get(&p).map(|i| i.children.clone()).unwrap_or_default() }
    } else if recursive {
        cat.items.values().filter(|i| !matches!(i.kind, Kind::View(_))).map(|i| i.id).collect()
    } else {
        cat.views.clone()
    };
    let include = q.list("includeItemTypes").map(|l| l.iter().map(|s| s.to_lowercase()).collect::<Vec<_>>());
    let exclude = q.list("excludeItemTypes").map(|l| l.iter().map(|s| s.to_lowercase()).collect::<Vec<_>>()).unwrap_or_default();
    let media = q.list("mediaTypes").map(|l| l.iter().map(|s| s.to_lowercase()).collect::<Vec<_>>());
    let filters = q.list("filters").unwrap_or_default().iter().map(|s| s.to_lowercase()).collect::<Vec<_>>();
    let search = q.get("searchTerm").map(|s| s.to_lowercase());
    let favorite = q.bool("isFavorite").or(if filters.contains(&"isfavorite".into()) { Some(true) } else { None });
    let is_played = q.bool("isPlayed").or(if filters.contains(&"isplayed".into()) {
        Some(true)
    } else if filters.contains(&"isunplayed".into()) {
        Some(false)
    } else {
        None
    });
    let resumable = filters.contains(&"isresumable".into());
    let folder = if filters.contains(&"isfolder".into()) { Some(true) } else if filters.contains(&"isnotfolder".into()) { Some(false) } else { None };
    let years = q.list("years").map(|l| l.iter().filter_map(|y| y.parse::<i32>().ok()).collect::<Vec<_>>());
    let album = q.list("albumIds").map(|l| l.iter().filter_map(|s| s.parse::<Guid>().ok()).collect::<Vec<_>>());
    let artist = q
        .list("artistIds")
        .or_else(|| q.list("albumArtistIds"))
        .map(|l| l.iter().filter_map(|s| s.parse::<Guid>().ok()).collect::<Vec<_>>());
    let played = app.state.all_played();
    ids.retain(|id| {
        let Some(it) = cat.items.get(id) else { return false };
        let t = type_name(it.kind).to_lowercase();
        let p = played.get(id).cloned().unwrap_or_default();
        include.as_ref().is_none_or(|inc| inc.contains(&t) || (inc.contains(&"video".to_string()) && matches!(it.kind, Kind::Movie | Kind::Episode | Kind::Video)))
            && !exclude.contains(&t)
            && media.as_ref().is_none_or(|m| m.contains(&format!("{:?}", media_type(it.kind)).to_lowercase()))
            && search.as_ref().is_none_or(|s| it.name.to_lowercase().contains(s.as_str()))
            && favorite.is_none_or(|f| p.favorite == f)
            && is_played.is_none_or(|f| p.played == f)
            && (!resumable || (p.position_ticks > 0 && !p.played))
            && folder.is_none_or(|f| it.file.is_none() == f)
            && years.as_ref().is_none_or(|ys| it.year.is_some_and(|y| ys.contains(&y)))
            && album.as_ref().is_none_or(|a| it.album.as_ref().is_some_and(|(x, _)| a.contains(x)))
            && artist.as_ref().is_none_or(|a| it.artist.as_ref().is_some_and(|(x, _)| a.contains(x)) || a.contains(&it.id))
    });
    sort(cat, &mut ids, q, &played);
    let full = q.has_field("MediaSources");
    let list = ids.iter().filter_map(|i| cat.items.get(i)).map(|it| dto(app, cat, it, full)).collect();
    page(list, q)
}

fn sort(cat: &Catalog, ids: &mut [Guid], q: &Query, played: &std::collections::HashMap<Guid, Played>) {
    let by = q.list("sortBy").unwrap_or_else(|| vec!["SortName".into()]);
    let desc = q.get("sortOrder").is_some_and(|s| s.to_lowercase().starts_with("desc"));
    ids.sort_by(|a, b| {
        let (x, y) = (&cat.items[a], &cat.items[b]);
        for key in &by {
            let o = match key.to_lowercase().as_str() {
                "productionyear" | "premieredate" => x.year.cmp(&y.year),
                "indexnumber" | "parentindexnumber" => (x.parent_index, x.index).cmp(&(y.parent_index, y.index)),
                "runtime" => x.run_time_ticks.cmp(&y.run_time_ticks),
                "dateplayed" => played.get(a).and_then(|p| p.last_played_ms).cmp(&played.get(b).and_then(|p| p.last_played_ms)),
                "playcount" => played.get(a).map(|p| p.play_count).cmp(&played.get(b).map(|p| p.play_count)),
                "random" => a.cmp(b),
                "album" => x.album.as_ref().map(|a| &a.1).cmp(&y.album.as_ref().map(|a| &a.1)),
                "albumartist" | "artist" => x.artist.as_ref().map(|a| &a.1).cmp(&y.artist.as_ref().map(|a| &a.1)),
                _ => x.sort_name.cmp(&y.sort_name),
            };
            if o != std::cmp::Ordering::Equal {
                return if desc { o.reverse() } else { o };
            }
        }
        x.sort_name.cmp(&y.sort_name)
    });
}

/// Latest in a view: films, series (for episodes), albums, books.
fn latest(app: &App, cat: &Catalog, q: &Query) -> Vec<BaseItemDto> {
    let parent = q.guid("parentId");
    let limit = q.int("limit").unwrap_or(16).max(0) as usize;
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    let mut files: Vec<&Item> = cat.items.values().filter(|i| i.file.is_some() && parent.is_none_or(|p| i.view == p)).collect();
    files.sort_by(|a, b| b.id.cmp(&a.id));
    for it in files {
        let shown = match it.kind {
            Kind::Episode => it.series.as_ref().map(|s| s.0),
            Kind::Audio => it.album.as_ref().map(|a| a.0),
            _ => Some(it.id),
        };
        if let Some(s) = shown {
            if seen.insert(s) {
                if let Some(x) = cat.items.get(&s) {
                    out.push(dto(app, cat, x, false));
                }
            }
        }
        if out.len() >= limit {
            break;
        }
    }
    out
}

fn resume(app: &App, cat: &Catalog, q: &Query) -> BaseItemDtoQueryResult {
    let media = q.list("mediaTypes").map(|l| l.iter().map(|s| s.to_lowercase()).collect::<Vec<_>>());
    let mut list: Vec<(u64, &Item)> = app
        .state
        .all_played()
        .into_iter()
        .filter(|(_, p)| p.position_ticks > 0 && !p.played)
        .filter_map(|(id, p)| cat.items.get(&id).map(|it| (p.last_played_ms.unwrap_or(0), it)))
        .filter(|(_, it)| media.as_ref().is_none_or(|m| m.contains(&format!("{:?}", media_type(it.kind)).to_lowercase())))
        .collect();
    list.sort_by(|a, b| b.0.cmp(&a.0));
    page(list.into_iter().map(|(_, it)| dto(app, cat, it, false)).collect(), q)
}

/// The next episode of each series being watched: after the last one played.
fn next_up(app: &App, cat: &Catalog, q: &Query) -> BaseItemDtoQueryResult {
    let only = q.guid("seriesId");
    let played = app.state.all_played();
    let mut series: Vec<(u64, Guid)> = Vec::new();
    for it in cat.items.values().filter(|i| i.kind == Kind::Series && only.is_none_or(|o| o == i.id)) {
        let mut eps: Vec<&Item> = cat.descendants(it.id).iter().filter_map(|d| cat.items.get(d)).filter(|e| e.kind == Kind::Episode && e.parent_index != Some(0)).collect();
        eps.sort_by(|a, b| a.sort_name.cmp(&b.sort_name));
        let last = eps.iter().rposition(|e| played.get(&e.id).is_some_and(|p| p.played));
        let Some(last) = last else { continue };
        if let Some(next) = eps.get(last + 1).filter(|e| !played.get(&e.id).is_some_and(|p| p.played)) {
            let when = played.get(&eps[last].id).and_then(|p| p.last_played_ms).unwrap_or(0);
            series.push((when, next.id));
        }
    }
    series.sort_by(|a, b| b.0.cmp(&a.0));
    page(series.iter().filter_map(|(_, id)| cat.items.get(id)).map(|it| dto(app, cat, it, false)).collect(), q)
}

/// A play report: the position, and at the end whether it counts as played
/// (past 90 %, as Jellyfin's default), or as not started (under 5 %).
fn playback(app: &App, cat: &Catalog, id: Guid, pos: Option<i64>, stopped: bool) {
    let ticks = cat.items.get(&id).and_then(|i| i.run_time_ticks).unwrap_or(0);
    app.state.update(id, stopped, |p| {
        p.last_played_ms = Some(now_ms());
        if let Some(pos) = pos {
            p.position_ticks = pos;
        }
        if stopped && ticks > 0 {
            let pct = p.position_ticks as f64 / ticks as f64;
            if pct >= 0.9 {
                p.played = true;
                p.play_count += 1;
                p.position_ticks = 0;
            } else if pct < 0.05 {
                p.position_ticks = 0;
            }
        }
    });
}

// ---------------------------------------------------------------- content

fn content_type(ext: &str) -> &'static str {
    match ext {
        "mkv" => "video/x-matroska",
        "mp4" | "m4v" => "video/mp4",
        "avi" => "video/x-msvideo",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "ts" | "m2ts" => "video/mp2t",
        "wmv" => "video/x-ms-wmv",
        "mpg" | "mpeg" => "video/mpeg",
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "m4a" | "m4b" | "alac" => "audio/mp4",
        "ogg" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        "aac" => "audio/aac",
        "srt" => "application/x-subrip",
        "vtt" => "text/vtt",
        "ass" | "ssa" => "text/x-ssa",
        _ => "application/octet-stream",
    }
}

/// How much one read asks for, and how many run ahead of what's sent.
const PIECE: u64 = 1 << 20;
const AHEAD: usize = 16;

/// A file, whole or the range asked for, read from vØrk as it's sent.
async fn stream_file(app: &Arc<App>, f: &crate::catalog::File, headers: &HeaderMap, head: bool) -> Response {
    let size = f.size;
    let range = headers.get(header::RANGE).and_then(|v| v.to_str().ok()).and_then(|r| parse_range(r, size));
    let (start, end, partial) = match range {
        Some((s, e)) => (s, e, true),
        None => (0, size.saturating_sub(1), false),
    };
    if size == 0 || start > end || start >= size {
        let mut r = status(StatusCode::RANGE_NOT_SATISFIABLE, "range not satisfiable");
        r.headers_mut().insert(header::CONTENT_RANGE, HeaderValue::from_str(&format!("bytes */{size}")).unwrap());
        return r;
    }
    let len = end - start + 1;
    let body = if head {
        Body::empty()
    } else {
        let (app, ns, cap) = (app.clone(), f.ns.clone(), f.cap.clone());
        let pieces = (0..len.div_ceil(PIECE)).map(move |i| {
            let off = start + i * PIECE;
            (off, PIECE.min(end + 1 - off))
        });
        let stream = futures_util::stream::iter(pieces)
            .map(move |(off, n)| {
                let (app, ns, cap) = (app.clone(), ns.clone(), cap.clone());
                async move { app.vork.read(&ns, &cap, off, n).await.map_err(std::io::Error::other) }
            })
            .buffered(AHEAD);
        Body::from_stream(stream)
    };
    let mut r = Response::new(body);
    *r.status_mut() = if partial { StatusCode::PARTIAL_CONTENT } else { StatusCode::OK };
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type(&f.container)));
    h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    if partial {
        h.insert(header::CONTENT_RANGE, HeaderValue::from_str(&format!("bytes {start}-{end}/{size}")).unwrap());
    }
    r
}

/// `bytes=a-b`, `bytes=a-`, `bytes=-n` (one range).
fn parse_range(r: &str, size: u64) -> Option<(u64, u64)> {
    let r = r.strip_prefix("bytes=")?.split(',').next()?.trim();
    let (a, b) = r.split_once('-')?;
    if a.is_empty() {
        let n: u64 = b.parse().ok()?;
        return Some((size.saturating_sub(n), size.saturating_sub(1)));
    }
    let a: u64 = a.parse().ok()?;
    let b: u64 = if b.is_empty() { size.saturating_sub(1) } else { b.parse::<u64>().ok()?.min(size.saturating_sub(1)) };
    Some((a, b))
}

async fn subtitle(app: &App, s: &crate::catalog::Subtitle, format: &str) -> Response {
    let data = match app.vork.read(&s.file.ns, &s.file.cap, 0, s.file.size.max(1)).await {
        Ok(d) => d,
        Err(e) => return status(StatusCode::BAD_GATEWAY, &e),
    };
    let text = String::from_utf8_lossy(&data).into_owned();
    if format == "vtt" && s.file.container == "srt" {
        return self::text(&srt_to_vtt(&text), "text/vtt");
    }
    self::text(&text, content_type(&s.file.container))
}

fn srt_to_vtt(srt: &str) -> String {
    let mut out = String::from("WEBVTT\n\n");
    for line in srt.trim_start_matches('\u{feff}').lines() {
        if line.contains("-->") {
            out.push_str(&line.replace(',', "."));
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    out
}

// ---------------------------------------------------------------- helpers

/// A request's query, its names matched without regard to case.
pub struct Query(Vec<(String, String)>);

impl Query {
    fn of(req: &Request) -> Query {
        let q = req.uri().query().unwrap_or("");
        Query(form_urlencoded::parse(q.as_bytes()).map(|(k, v)| (k.into_owned(), v.into_owned())).collect())
    }

    fn get(&self, name: &str) -> Option<String> {
        self.0.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.clone())
    }

    /// A list: comma-separated, or the name repeated.
    fn list(&self, name: &str) -> Option<Vec<String>> {
        let v: Vec<String> = self
            .0
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(name))
            .flat_map(|(_, v)| v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect::<Vec<_>>())
            .collect();
        if v.is_empty() {
            None
        } else {
            Some(v)
        }
    }

    fn bool(&self, name: &str) -> Option<bool> {
        self.get(name).and_then(|v| v.to_lowercase().parse().ok())
    }

    fn int(&self, name: &str) -> Option<i32> {
        self.get(name).and_then(|v| v.parse().ok())
    }

    fn guid(&self, name: &str) -> Option<Guid> {
        self.get(name).and_then(|v| v.parse().ok())
    }

    fn has_field(&self, f: &str) -> bool {
        self.list("fields").is_some_and(|l| l.iter().any(|x| x.eq_ignore_ascii_case(f)))
    }
}

fn get_ci<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object()?.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v)
}

async fn body_json(req: Request) -> Result<Value, String> {
    let bytes = axum::body::to_bytes(req.into_body(), 4 << 20).await.map_err(|e| e.to_string())?;
    if bytes.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}

fn percent_decode(s: &str) -> String {
    form_urlencoded::parse(format!("x={}", s.replace('+', "%2B")).as_bytes()).next().map(|(_, v)| v.into_owned()).unwrap_or_default()
}

pub fn iso(ms: u64) -> String {
    let secs = (ms / 1000) as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}0000Z", rem / 3600, rem % 3600 / 60, rem % 60, ms % 1000)
}

pub fn json_of<T: serde::Serialize>(v: &T) -> Response {
    match serde_json::to_vec(v) {
        Ok(bytes) => {
            let mut r = Response::new(Body::from(bytes));
            r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json; charset=utf-8"));
            r
        }
        Err(e) => status(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

fn text(s: &str, ct: &'static str) -> Response {
    let mut r = Response::new(Body::from(s.to_string()));
    r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
    r
}

fn no_content() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

pub fn status(code: StatusCode, msg: &str) -> Response {
    let mut r = json_of(&Value::from(msg));
    *r.status_mut() = code;
    r
}

fn not_done(m: &Matched) -> Response {
    let mut r = json_of(&json!({ "error": "not implemented in vork-media yet", "operation": m.op.id }));
    *r.status_mut() = StatusCode::NOT_IMPLEMENTED;
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_handled_operation_exists() {
        for id in HANDLED {
            assert!(vork_jellyfin::OPERATIONS.iter().any(|o| o.id == *id), "{id} isn't an operation");
        }
    }

    #[test]
    fn ranges() {
        assert_eq!(parse_range("bytes=0-", 100), Some((0, 99)));
        assert_eq!(parse_range("bytes=10-19", 100), Some((10, 19)));
        assert_eq!(parse_range("bytes=-10", 100), Some((90, 99)));
        assert_eq!(parse_range("bytes=50-500", 100), Some((50, 99)));
    }

    #[test]
    fn dates() {
        assert_eq!(iso(0), "1970-01-01T00:00:00.0000000Z");
        assert_eq!(iso(1_796_890_563_439), "2026-12-10T08:16:03.4390000Z");
    }

    #[test]
    fn subtitles_to_vtt() {
        assert_eq!(srt_to_vtt("1\n00:00:01,000 --> 00:00:02,500\nTere\n"), "WEBVTT\n\n1\n00:00:01.000 --> 00:00:02.500\nTere\n");
    }
}
