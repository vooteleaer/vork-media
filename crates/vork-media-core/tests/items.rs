//! An item read with its folder (ADR-0041): its pictures and subtitles come
//! from the records of its own folder, not from a whole library.

use std::collections::HashSet;

use libvork::{AttrValue, RecordView};
use vork_media_core::views::{item_of_records, next_after};
use vork_media_core::{item_json, Kind};

fn rec(id: u8, path: &str, extra: &[(&str, AttrValue)], blocks: &[&str]) -> RecordView {
    let mut attrs = vec![("path".to_string(), AttrValue::Str(path.into()))];
    attrs.extend(extra.iter().map(|(k, v)| (k.to_string(), v.clone())));
    let mut b = vec![format!("cap{id}:1000")];
    b.extend(blocks.iter().map(|s| s.to_string()));
    RecordView { id: format!("{id:032x}"), attrs, blocks: b }
}

fn s(v: &str) -> AttrValue {
    AttrValue::Str(v.into())
}

fn film(extra: &[(&str, AttrValue)], blocks: &[&str]) -> RecordView {
    let mut attrs = vec![("file.kind", s("movie")), ("file.title", s("Film")), ("file.year", AttrValue::Int(2001)), ("duration", AttrValue::Int(5400)), ("mime", s("video/x-matroska"))];
    attrs.extend(extra.iter().cloned());
    rec(1, "/Movies/Film (2001)/Film.mkv", &attrs, blocks)
}

fn folder() -> Vec<RecordView> {
    vec![
        rec(2, "/Movies/Film (2001)/poster.jpg", &[("mime", s("image/jpeg")), ("block:thumb", AttrValue::Int(1))], &["posterthumb"]),
        rec(3, "/Movies/Film (2001)/Film.en.srt", &[], &[]),
        rec(4, "/Movies/Film (2001)/Film.et.forced.srt", &[], &[]),
        rec(5, "/Movies/Film (2001)/fanart.jpg", &[("mime", s("image/jpeg"))], &[]),
        rec(6, "/Movies/Film (2001)/Other.de.srt", &[], &[]),
    ]
}

#[test]
fn a_catalogue_poster_wins_over_the_folders_and_the_frame() {
    let r = film(&[("block:poster", AttrValue::Int(1)), ("block:thumb", AttrValue::Int(2))], &["tmdbposter", "frame"]);
    let it = item_of_records("films", &r, &folder());
    assert_eq!(it.image.as_ref().map(|i| (i.thumb.as_str(), i.full.as_str())), Some(("tmdbposter", "tmdbposter")));
    assert_eq!(it.backdrop.as_ref().map(|i| i.full.as_str()), Some("cap5:1000"));
}

#[test]
fn the_folders_poster_wins_over_the_frame() {
    let r = film(&[("block:thumb", AttrValue::Int(1))], &["frame"]);
    let it = item_of_records("films", &r, &folder());
    assert_eq!(it.image.as_ref().map(|i| (i.thumb.as_str(), i.full.as_str())), Some(("posterthumb", "cap2:1000")));
    let alone = item_of_records("films", &r, &[]);
    assert_eq!(alone.image.as_ref().map(|i| i.thumb.as_str()), Some("frame"), "no folder poster: its frame");
}

#[test]
fn subtitles_beside_the_video_with_language_and_forced() {
    let it = item_of_records("films", &film(&[], &[]), &folder());
    let subs: Vec<(Option<&str>, bool, &str)> = it.subtitles.iter().map(|s| (s.language.as_deref(), s.forced, s.file.cap.as_str())).collect();
    assert_eq!(subs, vec![(Some("en"), false, "cap3:1000"), (Some("et"), true, "cap4:1000")], "another video's subtitles are not its");
}

#[test]
fn a_film_reads_as_the_catalog_gave_it() {
    let r = film(&[("media.title", s("The Film")), ("media.year", AttrValue::Int(2002)), ("media.overview", s("About")), ("media.match", AttrValue::Float(0.8))], &[]);
    let it = item_of_records("films", &r, &folder());
    assert_eq!((it.kind, it.name.as_str(), it.year), (Kind::Movie, "The Film", Some(2002)));
    let j = item_json(&it);
    assert_eq!(j["id"], format!("{:032x}", 1));
    assert_eq!(j["kind"], "movie");
    assert_eq!(j["name"], "The Film");
    assert_eq!(j["overview"], "About");
    assert_eq!(j["match"], 0.8);
    assert_eq!(j["durationMs"], 5_400_000);
    assert_eq!(j["file"]["ns"], "films");
    assert_eq!(j["file"]["cap"], "cap1:1000");
    assert_eq!(j["file"]["size"], 1000);
    assert_eq!(j["file"]["container"], "mkv");
    assert_eq!(j["subtitles"][1]["forced"], true);
    for k in ["sort", "parent", "index", "parentIndex", "series", "season", "album", "artist", "clip", "image", "backdrop"] {
        assert!(j.get(k).is_some(), "{k}");
    }
}

#[test]
fn an_episode_takes_media_keys_first() {
    let r = rec(
        7,
        "/Series/Mr. Bean/Season 1/Mr. Bean - S01E03 - Curse.mkv",
        &[("file.kind", s("episode")), ("file.series", s("Mr. Bean")), ("file.season", AttrValue::Int(1)), ("file.episode", AttrValue::Int(3)), ("file.title", s("Curse")), ("media.title", s("The Curse of Mr. Bean")), ("media.episode", AttrValue::Int(4))],
        &[],
    );
    let it = item_of_records("tv", &r, &[]);
    assert_eq!((it.kind, it.name.as_str(), it.index, it.parent_index), (Kind::Episode, "The Curse of Mr. Bean", Some(4), Some(1)));
    assert_eq!(it.series.as_ref().map(|s| s.1.as_str()), Some("Mr. Bean"));
    assert_eq!(it.season.as_ref().map(|s| s.1.as_str()), Some("Season 1"));
    let j = item_json(&it);
    assert_eq!(j["kind"], "episode");
    assert_eq!(j["series"]["name"], "Mr. Bean");
}

fn ep(id: u8, season: i64, episode: i64) -> (String, RecordView) {
    let r = rec(id, &format!("/S/Show - S{season:02}E{episode:02}.mkv"), &[("file.kind", s("episode")), ("file.series", s("Show")), ("file.season", AttrValue::Int(season)), ("file.episode", AttrValue::Int(episode))], &[]);
    ("tv".to_string(), r)
}

#[test]
fn next_up_is_the_first_unplayed_after_the_last_played() {
    let episodes = vec![ep(4, 1, 4), ep(1, 1, 1), ep(3, 1, 3), ep(2, 1, 2), ep(9, 0, 1)];
    let none = HashSet::new();
    let next = next_after((1, 2), &episodes, &none).unwrap();
    assert_eq!(next.1.id, format!("{:032x}", 3), "S01E03 after S01E02");
    let played: HashSet<String> = [format!("{:032x}", 3)].into_iter().collect();
    let next = next_after((1, 2), &episodes, &played).unwrap();
    assert_eq!(next.1.id, format!("{:032x}", 4), "a played S01E03 is skipped");
    assert!(next_after((1, 4), &episodes, &none).is_none(), "nothing after the last");
}

/// Plays kept in one library (the one chosen for them), the episodes in
/// another: what was played there still counts as played.
#[test]
fn plays_in_another_library_than_the_episodes_count() {
    use vork_media_core::views::played_items;
    use vork_media_core::Play;
    let episodes = vec![ep(1, 1, 1), ep(2, 1, 2), ep(3, 1, 3), ep(4, 1, 4)];
    let play = |id: u8, played: bool| Play { ns: "state".into(), record: None, item: format!("{id:032x}"), position_ms: 0, duration_ms: 0, played, at_ms: id as u64 };
    let plays = vec![play(2, true), play(3, true), play(4, false)];
    let played = played_items(&plays);
    assert_eq!(played.len(), 2, "only those played to their end");
    let next = next_after((1, 2), &episodes, &played).unwrap();
    assert_eq!(next.1.id, format!("{:032x}", 4), "S01E03, played in the state library, is skipped");
}

/// The lookup reads only the film's siblings and the folder's pictures, so
/// another film in the folder is known by a count, not by its record: a
/// folder several films share gives none of them its poster.
#[test]
fn a_folder_counted_as_shared_gives_no_film_its_poster() {
    use vork_media_core::views::item_of_found;
    let r = film(&[("block:thumb", AttrValue::Int(1))], &["frame"]);
    let shared = item_of_found("films", &r, &folder(), Some(2));
    assert_eq!(shared.image.as_ref().map(|i| i.thumb.as_str()), Some("frame"), "two videos in the folder: its own frame");
    assert!(shared.backdrop.is_none());
    assert_eq!(shared.subtitles.len(), 2, "its subtitles still");
    let alone = item_of_found("films", &r, &folder(), Some(1));
    assert_eq!(alone.image.as_ref().map(|i| i.full.as_str()), Some("cap2:1000"), "the only video: the folder's poster");
    assert_eq!(alone.backdrop.as_ref().map(|i| i.full.as_str()), Some("cap5:1000"));
}

/// A card's picture from its folder (one query per card shown): the first of
/// the names asked for that the folder has, images only, its own files only.
#[test]
fn a_folder_picture_by_the_names_asked_first() {
    use vork_media_core::views::picture_named;
    let recs = vec![
        rec(2, "/Music/A/B/folder.jpg", &[("block:thumb", AttrValue::Int(1))], &["small"]),
        rec(3, "/Music/A/B/cover.png", &[], &[]),
        rec(4, "/Music/A/B/cover.txt", &[], &[]),
        rec(5, "/Music/A/B/CD1/cover.jpg", &[], &[]),
    ];
    let names = vec!["cover".to_string(), "folder".to_string()];
    let i = picture_named("m", "/Music/A/B", &recs, &names).unwrap();
    assert_eq!((i.thumb.as_str(), i.full.as_str()), ("cap3:1000", "cap3:1000"), "cover before folder, not the one below");
    let i = picture_named("m", "/Music/A/B", &recs, &["folder".to_string()]).unwrap();
    assert_eq!((i.thumb.as_str(), i.full.as_str()), ("small", "cap2:1000"), "its small block as the thumb");
    assert!(picture_named("m", "/Music/A/B", &recs, &["front".to_string()]).is_none());
}

/// Review Focus 1: a file in a series' folder (path: an episode) that
/// vork-classify matched as a film shows once, under its `file.kind`
/// (episodes, by `file.series`/`file.season`), titled and pictured by
/// `media.*`; and a film's file classify called an episode stays a film.
#[test]
fn a_file_classify_matched_otherwise_stays_under_its_file_kind() {
    let r = rec(
        8,
        "/Series/Mr. Bean/Season 1/Bean.mkv",
        &[
            ("file.kind", s("episode")), ("file.series", s("Mr. Bean")), ("file.season", AttrValue::Int(1)), ("file.episode", AttrValue::Int(14)),
            ("file.title", s("Bean")), ("media.title", s("Bean: The Ultimate Disaster Movie")), ("media.year", AttrValue::Int(1997)), ("block:poster", AttrValue::Int(1)),
        ],
        &["filmposter"],
    );
    let folder = vec![rec(9, "/Series/Mr. Bean/Season 1/poster.jpg", &[], &[])];
    let it = item_of_records("tv", &r, &folder);
    assert_eq!(it.kind, Kind::Episode, "under its file.kind");
    assert_eq!(it.name, "Bean: The Ultimate Disaster Movie", "titled by media.title");
    assert_eq!(it.year, Some(1997));
    assert_eq!(it.image.as_ref().map(|i| i.full.as_str()), Some("filmposter"), "pictured by classify's poster, not the season's");
    assert_eq!(it.series.as_ref().map(|s| s.1.as_str()), Some("Mr. Bean"), "in its folder's series");
    assert_eq!((it.parent_index, it.index), (Some(1), Some(14)));

    let f = rec(
        10,
        "/Movies/Bean (1997)/Bean.mkv",
        &[("file.kind", s("movie")), ("file.title", s("Bean")), ("media.series", s("Mr. Bean")), ("media.season", AttrValue::Int(1)), ("media.episode", AttrValue::Int(14)), ("media.title", s("Bean (special)"))],
        &[],
    );
    let it = item_of_records("films", &f, &[]);
    assert_eq!(it.kind, Kind::Movie, "a film's file stays a film");
    assert_eq!(it.name, "Bean (special)");
    assert!(it.series.is_none() && it.season.is_none(), "not put in a series");
}

/// An audiobook's part carries its book's title (`file.title`, the group
/// value of the books view) as its album: playing a part goes on with the
/// next ones of that book.
#[test]
fn a_books_part_carries_its_books_title() {
    let r = rec(
        11,
        "/Books/Orwell/1984/02.mp3",
        &[("file.kind", s("audiobook")), ("file.title", s("1984")), ("media.title", s("Nineteen Eighty-Four")), ("file.artist", s("George Orwell"))],
        &[],
    );
    let it = item_of_records("books", &r, &[]);
    assert_eq!(it.kind, Kind::AudioBook);
    assert_eq!(it.album.as_ref().map(|a| a.1.as_str()), Some("1984"));
    assert_eq!(item_json(&it)["album"]["name"], "1984");
}
