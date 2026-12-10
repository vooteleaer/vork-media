//! Transcoding: what a file holds (ffprobe), whether a client can play it as
//! it is, and HLS made by ffmpeg when it cannot.
//!
//! ffmpeg reads the file from this server itself (the plain stream, with an
//! internal token), so it never sees vØrk storage. Segments are cut on a
//! fixed grid (every `SEGMENT` seconds, a keyframe forced on each), so a job
//! started anywhere in the file makes the same segments as one started at
//! the beginning: a seek far ahead just starts a new job there. The video
//! playlist lists every segment of the whole file up front (VOD).
//!
//! Encoders, best first: VAAPI with the GPU decoding too, VAAPI with the
//! CPU decoding (codecs the GPU can't decode), then libx264 on the CPU. A
//! mode that fails before its first segment is not tried again for that
//! file.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::process::{Child, Command};
use vork_jellyfin::Guid;

use crate::catalog::Item;
use crate::App;

/// The ladders of adaptive streams, best first: height, video bitrate.
const H264_RUNGS: [(i32, u64); 4] = [(1080, 6_000_000), (720, 3_000_000), (480, 1_400_000), (360, 700_000)];
/// HEVC: about two thirds of H.264's bitrate for the same picture; 4K too.
/// 1080p at 3.5 Mb/s: Media3 starts at the best variant under ~70% of its
/// first guess of the link (about 5 Mb/s on Wi-Fi here), and at 4 it began
/// at 720p every time.
const HEVC_RUNGS: [(i32, u64); 5] = [(2160, 14_000_000), (1080, 3_500_000), (720, 2_000_000), (480, 1_000_000), (360, 500_000)];

/// Segment length in seconds.
pub const SEGMENT: f64 = 6.0;
/// Audio bitrate of a transcode.
pub const AUDIO_BITRATE: u64 = 192_000;
/// How far ffmpeg may run ahead of the last segment asked for before it is
/// paused (segments), and where it is let go again.
const AHEAD_PAUSE: i64 = 20;
const AHEAD_RESUME: i64 = 10;
/// Segments kept behind the last one asked for (players re-ask a few).
const KEEP_BEHIND: i64 = 4;
/// A job nobody asked anything of for this long is stopped.
const IDLE: Duration = Duration::from_secs(180);

#[derive(Clone, Debug, Default)]
pub struct Probe {
    pub duration: f64,
    pub bitrate: Option<u64>,
    pub video: Option<VideoStream>,
    pub audio: Vec<AudioStream>,
}

#[derive(Clone, Debug, Default)]
pub struct VideoStream {
    pub index: i32,
    pub codec: String,
    pub profile: Option<String>,
    pub level: Option<i32>,
    pub width: i32,
    pub height: i32,
    pub pix_fmt: Option<String>,
    pub bit_depth: Option<i32>,
    pub frame_rate: Option<f32>,
    pub bitrate: Option<u64>,
    /// ffprobe's color_transfer: smpte2084 is HDR10, arib-std-b67 HLG.
    pub transfer: Option<String>,
    pub aspect: Option<String>,
    pub ref_frames: Option<i32>,
}

#[derive(Clone, Debug, Default)]
pub struct AudioStream {
    pub index: i32,
    pub codec: String,
    pub channels: Option<i32>,
    pub layout: Option<String>,
    pub sample_rate: Option<i32>,
    pub language: Option<String>,
    pub title: Option<String>,
    pub default: bool,
    pub bitrate: Option<u64>,
}

impl Probe {
    pub fn from_ffprobe(v: &Value) -> Probe {
        let num = |v: Option<&Value>| -> Option<f64> {
            v.and_then(|x| x.as_f64().or_else(|| x.as_str().and_then(|s| s.parse().ok())))
        };
        let format = v.get("format");
        let mut p = Probe {
            duration: num(format.and_then(|f| f.get("duration"))).unwrap_or(0.0),
            bitrate: num(format.and_then(|f| f.get("bit_rate"))).map(|b| b as u64),
            ..Default::default()
        };
        for s in v.get("streams").and_then(|s| s.as_array()).into_iter().flatten() {
            let kind = s.get("codec_type").and_then(|x| x.as_str()).unwrap_or("");
            let index = s.get("index").and_then(|x| x.as_i64()).unwrap_or(0) as i32;
            let codec = s.get("codec_name").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let tags = s.get("tags");
            let tag = |k: &str| tags.and_then(|t| t.get(k)).and_then(|x| x.as_str()).map(str::to_string);
            let disposition = |k: &str| s.get("disposition").and_then(|d| d.get(k)).and_then(|x| x.as_i64()).unwrap_or(0) == 1;
            match kind {
                // Cover art comes as a video stream: not the video.
                "video" if p.video.is_none() && !disposition("attached_pic") => {
                    let rate = s.get("avg_frame_rate").and_then(|x| x.as_str()).and_then(|r| {
                        let (a, b) = r.split_once('/')?;
                        let (a, b): (f32, f32) = (a.parse().ok()?, b.parse().ok()?);
                        (b > 0.0 && a > 0.0).then_some(a / b)
                    });
                    let pix_fmt = s.get("pix_fmt").and_then(|x| x.as_str()).map(str::to_string);
                    let bit_depth = s
                        .get("bits_per_raw_sample")
                        .and_then(|x| x.as_str())
                        .and_then(|b| b.parse().ok())
                        .or_else(|| pix_fmt.as_deref().map(|f| if f.contains("10") { 10 } else if f.contains("12") { 12 } else { 8 }));
                    p.video = Some(VideoStream {
                        index,
                        codec,
                        profile: s.get("profile").and_then(|x| x.as_str()).map(str::to_string),
                        level: s.get("level").and_then(|x| x.as_i64()).map(|l| l as i32),
                        width: s.get("width").and_then(|x| x.as_i64()).unwrap_or(0) as i32,
                        height: s.get("height").and_then(|x| x.as_i64()).unwrap_or(0) as i32,
                        pix_fmt,
                        bit_depth,
                        frame_rate: rate,
                        bitrate: num(s.get("bit_rate")).map(|b| b as u64),
                        transfer: s.get("color_transfer").and_then(|x| x.as_str()).map(str::to_string),
                        aspect: s.get("display_aspect_ratio").and_then(|x| x.as_str()).filter(|a| *a != "0:1").map(str::to_string),
                        ref_frames: s.get("refs").and_then(|x| x.as_i64()).map(|r| r as i32),
                    });
                }
                "audio" => p.audio.push(AudioStream {
                    index,
                    codec,
                    channels: s.get("channels").and_then(|x| x.as_i64()).map(|c| c as i32),
                    layout: s.get("channel_layout").and_then(|x| x.as_str()).map(str::to_string),
                    sample_rate: num(s.get("sample_rate")).map(|r| r as i32),
                    language: tag("language").filter(|l| l != "und"),
                    title: tag("title"),
                    default: disposition("default"),
                    bitrate: num(s.get("bit_rate")).map(|b| b as u64),
                }),
                _ => {}
            }
        }
        if p.audio.iter().all(|a| !a.default) {
            if let Some(a) = p.audio.first_mut() {
                a.default = true;
            }
        }
        p
    }

    pub fn default_audio(&self) -> Option<&AudioStream> {
        self.audio.iter().find(|a| a.default).or(self.audio.first())
    }
}

/// How a client is to play a file.
#[derive(Clone, Debug)]
pub struct Decision {
    pub direct: bool,
    pub reasons: Vec<&'static str>,
    pub max_bitrate: u64,
    pub audio: Option<i32>,
    /// The client takes HEVC in a transcode (its TranscodingProfiles say so).
    pub hevc: bool,
}

/// The name a client profile uses for a container (file extension).
fn container_names(ext: &str) -> &'static [&'static str] {
    match ext {
        "mkv" | "mka" => &["mkv", "matroska", "webm"],
        "webm" => &["webm", "mkv", "matroska"],
        "mp4" | "m4v" | "mov" => &["mp4", "m4v", "mov"],
        "avi" => &["avi"],
        "ts" | "m2ts" | "mts" => &["ts", "mpegts", "m2ts"],
        "mpg" | "mpeg" => &["mpeg", "mpg"],
        "wmv" | "asf" => &["asf", "wmv"],
        "flv" => &["flv"],
        _ => &[],
    }
}

fn list(v: Option<&Value>) -> Vec<String> {
    v.and_then(|x| x.as_str())
        .map(|s| s.split(',').map(|p| p.trim().to_ascii_lowercase()).filter(|p| !p.is_empty()).collect())
        .unwrap_or_default()
}

fn get_ci<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object()?.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v)
}

/// Whether a client (its PlaybackInfo request: the body's DeviceProfile and
/// flags, the query's MaxStreamingBitrate) can play a file as it is.
pub fn decide(probe: &Probe, container: &str, body: &Value, max_query: Option<u64>, audio_query: Option<i32>) -> Decision {
    let flag = |k: &str| get_ci(body, k).and_then(|v| v.as_bool());
    let max_bitrate = get_ci(body, "MaxStreamingBitrate")
        .and_then(|v| v.as_u64())
        .or(max_query)
        .filter(|b| *b > 0)
        .unwrap_or(u64::MAX);
    let audio_index = get_ci(body, "AudioStreamIndex").and_then(|v| v.as_i64()).map(|i| i as i32).or(audio_query);
    let audio = audio_index
        .and_then(|i| probe.audio.iter().find(|a| a.index == i))
        .or(probe.default_audio());
    // HEVC in TS: said by a transcoding profile, or by a direct play
    // profile for TS (Jellyfin's Android app asks transcodes for H.264
    // only, yet plays HEVC in TS as it is).
    let takes_hevc_ts = |list_name: &str| {
        get_ci(body, "DeviceProfile")
            .and_then(|p| get_ci(p, list_name))
            .and_then(|v| v.as_array())
            .is_some_and(|ps| {
                ps.iter().any(|p| {
                    let kind = get_ci(p, "Type").and_then(|t| t.as_str()) == Some("Video");
                    let container = list(get_ci(p, "Container"));
                    let ts = container.is_empty() || container.iter().any(|c| c == "ts" || c == "mpegts");
                    kind && ts && list(get_ci(p, "VideoCodec")).iter().any(|c| c == "hevc" || c == "h265")
                })
            })
    };
    let hevc = takes_hevc_ts("TranscodingProfiles") || takes_hevc_ts("DirectPlayProfiles");
    let mut d = Decision { direct: true, reasons: Vec::new(), max_bitrate, audio: audio.map(|a| a.index), hevc };
    let Some(video) = &probe.video else {
        return d; // audio: played as it is
    };
    if flag("EnableDirectPlay") == Some(false) && flag("EnableDirectStream") == Some(false) {
        d.direct = false;
        d.reasons.push("DirectPlayError");
    }
    if let Some(profile) = get_ci(body, "DeviceProfile").filter(|p| p.is_object()) {
        let profiles: Vec<&Value> = get_ci(profile, "DirectPlayProfiles")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter(|p| get_ci(p, "Type").and_then(|t| t.as_str()) == Some("Video")).collect())
            .unwrap_or_default();
        let names = container_names(container);
        let (mut c_ok, mut v_ok, mut a_ok) = (false, false, false);
        for p in &profiles {
            let cs = list(get_ci(p, "Container"));
            let vs = list(get_ci(p, "VideoCodec"));
            let as_ = list(get_ci(p, "AudioCodec"));
            let c = cs.is_empty() || cs.iter().any(|c| names.contains(&c.as_str()) || c == container);
            let v = vs.is_empty() || vs.iter().any(|c| *c == video.codec);
            let a = audio.is_none() || as_.is_empty() || audio.is_some_and(|au| as_.iter().any(|c| *c == au.codec));
            c_ok |= c;
            v_ok |= c && v;
            a_ok |= c && v && a;
        }
        if !c_ok {
            d.reasons.push("ContainerNotSupported");
        } else if !v_ok {
            d.reasons.push("VideoCodecNotSupported");
        } else if !a_ok {
            d.reasons.push("AudioCodecNotSupported");
        }
    }
    if probe.bitrate.is_some_and(|b| b > max_bitrate) {
        d.reasons.push("ContainerBitrateExceedsLimit");
    }
    if !d.reasons.is_empty() {
        d.direct = false;
    }
    d
}

/// What a transcode makes: the same parameters make the same segments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Params {
    pub item: Guid,
    pub height: i32,
    pub video_bitrate: u64,
    pub audio: Option<i32>,
    /// HEVC rather than H.264.
    pub hevc: bool,
}

/// A height an encoder takes as it is: AMD's HEVC encoder pads to 16 rows
/// and doesn't say so (1080 came out as 1088), so HEVC heights are
/// multiples of 16.
fn align(h: i32, hevc: bool) -> i32 {
    if hevc {
        h & !15
    } else {
        h & !1
    }
}

/// A source's size as the height of the 16:9 box it fills: a 3840×2080
/// film is 2160 (its width fills a 4K box).
fn box_height(probe: &Probe) -> i32 {
    probe.video.as_ref().map(|v| v.height.max(v.width * 9 / 16)).unwrap_or(1080).max(240)
}

impl Params {
    fn rungs(hevc: bool) -> &'static [(i32, u64)] {
        if hevc {
            &HEVC_RUNGS
        } else {
            &H264_RUNGS
        }
    }

    /// The best variant under a client's limit (with the audio): the
    /// highest rung it carries, never above the source's size or bitrate.
    pub fn for_limit(item: Guid, probe: &Probe, max_bitrate: u64, audio: Option<i32>, hevc: bool) -> Params {
        let source_h = box_height(probe);
        let budget = max_bitrate.saturating_sub(AUDIO_BITRATE).min(60_000_000);
        let rungs = Params::rungs(hevc);
        // A rung needs its source to be at least as big as the rung below it.
        let usable = |i: usize| i + 1 == rungs.len() || rungs[i + 1].0 < source_h;
        let (h, vb) = (0..rungs.len())
            .find(|&i| usable(i) && rungs[i].1 * 4 / 5 <= budget)
            .map(|i| rungs[i])
            .unwrap_or(*rungs.last().unwrap());
        let source = probe.bitrate.unwrap_or(u64::MAX);
        let video_bitrate = budget.min(vb).min(source).max(300_000);
        Params { item, height: h, video_bitrate, audio, hevc }
    }

    /// The variants of an adaptive stream, best first: the one for the
    /// client's limit, then each lower rung of the ladder.
    pub fn ladder(top: &Params, _probe: &Probe) -> Vec<Params> {
        let mut out = vec![top.clone()];
        for &(h, vb) in Params::rungs(top.hevc) {
            let last = out.last().unwrap();
            if h < last.height && vb < last.video_bitrate {
                out.push(Params { item: top.item, height: h, video_bitrate: vb, audio: top.audio, hevc: top.hevc });
            }
        }
        out
    }

    pub fn from_query(item: Guid, q: &dyn Fn(&str) -> Option<String>) -> Option<Params> {
        Some(Params {
            item,
            height: q("MaxHeight")?.parse().ok()?,
            video_bitrate: q("VideoBitrate")?.parse().ok()?,
            audio: q("AudioStreamIndex").and_then(|a| a.parse().ok()),
            hevc: q("VideoCodec").is_some_and(|c| {
                let first = c.split(',').next().unwrap_or("").to_ascii_lowercase();
                first == "hevc" || first == "h265"
            }),
        })
    }

    pub fn codec(&self) -> &'static str {
        if self.hevc {
            "hevc"
        } else {
            "h264"
        }
    }

    /// The RFC 6381 codec string of the video, for the master playlist.
    pub fn codecs(&self) -> String {
        if self.hevc {
            let level = match self.height {
                h if h > 1080 => 150,
                h if h > 720 => 123,
                h if h > 480 => 93,
                _ => 90,
            };
            format!("hvc1.1.6.L{level}.B0")
        } else {
            let level = if self.height > 720 { "640029" } else if self.height > 480 { "64001f" } else { "64001e" };
            format!("avc1.{level}")
        }
    }

    /// The picture's size: the source fitted in the variant's 16:9 box
    /// (1080 is 1920×1080: a decoder's limit is a width too, and a wide
    /// film at 1080 rows is wider than 1920), never made bigger.
    pub fn size(&self, probe: &Probe) -> (i32, i32) {
        let (bw, bh) = ((self.height * 16 / 9) as f64, self.height as f64);
        let (sw, sh) = match &probe.video {
            Some(v) if v.width > 0 && v.height > 0 => (v.width as f64, v.height as f64),
            _ => (bw, bh),
        };
        let scale = (bw / sw).min(bh / sh).min(1.0);
        let w = ((sw * scale).round() as i32) & !1;
        let h = align((sh * scale).round() as i32, self.hevc);
        (w.max(2), h.max(2))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Mode {
    /// GPU decodes and encodes.
    Vaapi,
    /// CPU decodes, GPU encodes.
    VaapiUpload,
    /// CPU only.
    Software,
}

struct Job {
    params: Params,
    dir: PathBuf,
    child: Child,
    mode: Mode,
    start: i64,
    /// The last segment asked for.
    asked: i64,
    paused: bool,
    /// Paused because its player switched to another variant: stays paused
    /// until asked again.
    parked: bool,
    touched: Instant,
}

pub struct Transcoder {
    ffmpeg: String,
    ffprobe: String,
    vaapi: Option<String>,
    root: PathBuf,
    probes: Mutex<HashMap<String, Arc<Probe>>>,
    jobs: tokio::sync::Mutex<HashMap<String, Job>>,
    /// Modes that failed for a file (by item).
    failed: Mutex<HashSet<(Guid, Mode)>>,
    /// Play sessions stopped lately: a player that is going away still asks
    /// for a segment or two, which must not start them again.
    ended: Mutex<HashMap<String, Instant>>,
}

impl Transcoder {
    pub fn new(ffmpeg: String, vaapi: Option<String>, root: PathBuf) -> Transcoder {
        let ffprobe = match ffmpeg.rfind("ffmpeg") {
            Some(i) => format!("{}ffprobe{}", &ffmpeg[..i], &ffmpeg[i + 6..]),
            None => "ffprobe".into(),
        };
        let _ = std::fs::remove_dir_all(&root);
        Transcoder {
            ffmpeg,
            ffprobe,
            vaapi,
            root,
            probes: Mutex::new(HashMap::new()),
            jobs: tokio::sync::Mutex::new(HashMap::new()),
            failed: Mutex::new(HashSet::new()),
            ended: Mutex::new(HashMap::new()),
        }
    }

    /// A file's probe if it was made already (never probes).
    pub fn cached(&self, cap: &str) -> Option<Arc<Probe>> {
        self.probes.lock().unwrap().get(cap).cloned()
    }

    /// What a file holds: probed once, then kept (in memory and in DATA).
    pub async fn probe(&self, app: &App, it: &Item) -> Option<Arc<Probe>> {
        let f = it.file.as_ref()?;
        if let Some(p) = self.probes.lock().unwrap().get(&f.cap) {
            return Some(p.clone());
        }
        let cache = app.config.data.join("probe").join(format!("{}.json", it.id));
        let json = match tokio::fs::read(&cache).await.ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) {
            Some(v) if v.get("cap").and_then(|c| c.as_str()) == Some(&f.cap) => v,
            _ => {
                let url = internal_url(app, it.id);
                let out = tokio::time::timeout(
                    Duration::from_secs(60),
                    Command::new(&self.ffprobe)
                        .args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams", &url])
                        .kill_on_drop(true)
                        .output(),
                )
                .await;
                let mut v: Value = match out {
                    Ok(Ok(o)) if o.status.success() => serde_json::from_slice(&o.stdout).ok()?,
                    Ok(Ok(o)) => {
                        eprintln!("ffprobe {}: {}", it.name, String::from_utf8_lossy(&o.stderr).trim());
                        return None;
                    }
                    Ok(Err(e)) => {
                        eprintln!("ffprobe: {e}");
                        return None;
                    }
                    Err(_) => {
                        eprintln!("ffprobe {}: timed out", it.name);
                        return None;
                    }
                };
                v["cap"] = Value::String(f.cap.clone());
                let _ = tokio::fs::create_dir_all(cache.parent().unwrap()).await;
                let _ = tokio::fs::write(&cache, serde_json::to_vec(&v).unwrap_or_default()).await;
                v
            }
        };
        let p = Arc::new(Probe::from_ffprobe(&json));
        self.probes.lock().unwrap().insert(f.cap.clone(), p.clone());
        Some(p)
    }

    /// Segment `n` of a transcode for a play session: from the running job,
    /// or from a new one started at `n`.
    pub async fn segment(&self, app: &App, probe: &Probe, session: &str, params: Params, n: i64) -> Result<PathBuf, String> {
        // A job per variant: a player switching between them leaves the
        // other one paused (it is ahead) until it idles out.
        {
            let mut ended = self.ended.lock().unwrap();
            ended.retain(|_, at| at.elapsed() < Duration::from_secs(60));
            if ended.contains_key(session) {
                return Err("the play session has ended".into());
            }
        }
        let key = format!("{session}/{}{}p{}", params.codec(), params.height, params.video_bitrate / 1000);
        let prefix = format!("{session}/");
        let session = key.as_str();
        {
            // The player's other variants stop taking the GPU.
            let mut jobs = self.jobs.lock().await;
            for (k, j) in jobs.iter_mut() {
                if k.starts_with(&prefix) && k != session && !j.parked {
                    pause(&j.child);
                    j.paused = true;
                    j.parked = true;
                }
            }
        }
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            {
                let mut jobs = self.jobs.lock().await;
                let keep = match jobs.get_mut(session) {
                    Some(j) if j.params == params => {
                        let file = j.dir.join(format!("s{n}.ts"));
                        let made = produced(&j.dir);
                        j.touched = Instant::now();
                        if j.parked {
                            j.parked = false;
                            j.paused = false;
                            resume(&j.child);
                        }
                        if file.exists() {
                            j.asked = n;
                            forget_behind(&j.dir, n);
                            return Ok(file);
                        }
                        if n >= j.start && n <= made.max(j.start) + 3 {
                            j.asked = j.asked.max(n);
                            if j.paused {
                                resume(&j.child);
                                j.paused = false;
                            }
                            match j.child.try_wait() {
                                Ok(Some(status)) => {
                                    if made < j.start {
                                        // Failed before its first segment: next mode.
                                        self.failed.lock().unwrap().insert((params.item, j.mode));
                                        eprintln!("transcode {:?} failed ({status}); trying the next way", j.mode);
                                        false
                                    } else {
                                        return Err(format!("transcode ended ({status}) before segment {n}"));
                                    }
                                }
                                _ => true,
                            }
                        } else {
                            false
                        }
                    }
                    _ => false,
                };
                if !keep {
                    if let Some(mut old) = jobs.remove(session) {
                        let _ = old.child.start_kill();
                        let _ = std::fs::remove_dir_all(&old.dir);
                    }
                    let job = self.start(app, probe, session, &params, n)?;
                    jobs.insert(session.to_string(), job);
                }
            }
            if Instant::now() > deadline {
                return Err(format!("segment {n} not made in time"));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    fn start(&self, app: &App, probe: &Probe, session: &str, p: &Params, n: i64) -> Result<Job, String> {
        let failed = self.failed.lock().unwrap().clone();
        let video = probe.video.as_ref().ok_or("no video to transcode")?;
        let gpu_decodes = matches!(video.codec.as_str(), "h264" | "hevc" | "vp9" | "mpeg2video" | "vc1")
            && !(video.codec == "h264" && video.bit_depth.unwrap_or(8) > 8);
        let mode = [Mode::Vaapi, Mode::VaapiUpload, Mode::Software]
            .into_iter()
            .filter(|m| self.vaapi.is_some() || *m == Mode::Software)
            .filter(|m| *m != Mode::Vaapi || gpu_decodes)
            .find(|m| !failed.contains(&(p.item, *m)))
            .ok_or("every way to transcode failed")?;
        let dir = self.root.join(session.replace(|c: char| !c.is_ascii_alphanumeric(), "_"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let start_s = n as f64 * SEGMENT;
        let mut args: Vec<String> = vec!["-hide_banner".into(), "-loglevel".into(), "error".into(), "-nostdin".into()];
        let dev = self.vaapi.clone().unwrap_or_default();
        match mode {
            Mode::Vaapi => args.extend(
                ["-init_hw_device", &format!("vaapi=va:{dev}"), "-filter_hw_device", "va", "-hwaccel", "vaapi", "-hwaccel_device", "va", "-hwaccel_output_format", "vaapi"]
                    .map(String::from),
            ),
            Mode::VaapiUpload => args.extend(["-init_hw_device", &format!("vaapi=va:{dev}"), "-filter_hw_device", "va"].map(String::from)),
            Mode::Software => {}
        }
        if n > 0 {
            args.extend(["-ss".into(), format!("{start_s:.3}")]);
        }
        args.extend(["-i".into(), internal_url(app, p.item)]);
        args.extend(["-copyts", "-start_at_zero", "-avoid_negative_ts", "disabled", "-map_metadata", "-1", "-map_chapters", "-1"].map(String::from));
        args.extend(["-map".into(), format!("0:{}", video.index)]);
        if let Some(a) = p.audio.or(probe.default_audio().map(|a| a.index)) {
            args.extend(["-map".into(), format!("0:{a}")]);
        }
        let ((w, h), vb) = (p.size(probe), p.video_bitrate);
        match mode {
            Mode::Vaapi => args.extend(["-vf".into(), format!("scale_vaapi=w={w}:h={h}:format=nv12"), "-c:v".into(), format!("{}_vaapi", p.codec())]),
            Mode::VaapiUpload => args.extend([
                "-vf".into(),
                format!("format=nv12,hwupload,scale_vaapi=w={w}:h={h}"),
                "-c:v".into(),
                format!("{}_vaapi", p.codec()),
            ]),
            Mode::Software if p.hevc => args.extend(
                ["-vf", &format!("scale={w}:{h},format=yuv420p"), "-c:v", "libx265", "-preset", "ultrafast", "-x265-params", "scenecut=0:log-level=error"]
                    .map(String::from),
            ),
            Mode::Software => args.extend(
                ["-vf", &format!("scale={w}:{h},format=yuv420p"), "-c:v", "libx264", "-preset", "veryfast", "-sc_threshold", "0"].map(String::from),
            ),
        }
        args.extend(
            [
                "-b:v", &vb.to_string(), "-maxrate", &vb.to_string(), "-bufsize", &(vb * 2).to_string(),
                "-g", "10000", "-force_key_frames", &format!("expr:if(isnan(prev_forced_t),1,gte(t,prev_forced_t+{SEGMENT}))"),
                "-c:a", "aac", "-ac", "2", "-b:a", &AUDIO_BITRATE.to_string(),
                "-sn", "-dn", "-max_muxing_queue_size", "2048",
                "-f", "hls", "-hls_time", &SEGMENT.to_string(), "-hls_list_size", "0", "-hls_segment_type", "mpegts",
                "-start_number", &n.to_string(), "-hls_flags", "temp_file",
                "-hls_segment_filename", &dir.join("s%d.ts").to_string_lossy(),
            ]
            .map(String::from),
        );
        args.push(dir.join("out.m3u8").to_string_lossy().into_owned());
        let child = Command::new(&self.ffmpeg)
            .args(&args)
            .kill_on_drop(true)
            .stdin(std::process::Stdio::null())
            .spawn()
            .map_err(|e| format!("{}: {e}", self.ffmpeg))?;
        eprintln!("transcode {session}: {:?} {} {}p {} kb/s from segment {n}", mode, p.codec(), h, vb / 1000);
        Ok(Job { params: p.clone(), dir, child, mode, start: n, asked: n, paused: false, parked: false, touched: Instant::now() })
    }

    /// Stops a play session's transcode (or every one when `None`).
    pub async fn stop(&self, session: Option<&str>) {
        if let Some(s) = session {
            self.ended.lock().unwrap().insert(s.to_string(), Instant::now());
        }
        let mut jobs = self.jobs.lock().await;
        let keys: Vec<String> = jobs
            .keys()
            .filter(|k| session.is_none_or(|s| k.split('/').next() == Some(s)))
            .cloned()
            .collect();
        for k in keys {
            if let Some(mut j) = jobs.remove(&k) {
                resume(&j.child);
                let _ = j.child.start_kill();
                let _ = std::fs::remove_dir_all(&j.dir);
                eprintln!("transcode {k}: stopped");
            }
        }
    }

    /// Every few seconds: pauses jobs far ahead of their player, lets them
    /// go again, ends idle ones.
    pub async fn tend(&self) {
        let mut jobs = self.jobs.lock().await;
        let mut idle = Vec::new();
        for (k, j) in jobs.iter_mut() {
            if j.touched.elapsed() > IDLE {
                idle.push(k.clone());
                continue;
            }
            let ahead = produced(&j.dir) - j.asked;
            if !j.paused && ahead > AHEAD_PAUSE {
                pause(&j.child);
                j.paused = true;
            } else if j.paused && !j.parked && ahead < AHEAD_RESUME {
                resume(&j.child);
                j.paused = false;
            }
        }
        for k in idle {
            if let Some(mut j) = jobs.remove(&k) {
                resume(&j.child);
                let _ = j.child.start_kill();
                let _ = std::fs::remove_dir_all(&j.dir);
                eprintln!("transcode {k}: idle, stopped");
            }
        }
    }
}

/// The highest segment number made so far (-1 if none).
fn produced(dir: &Path) -> i64 {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            name.strip_prefix('s')?.strip_suffix(".ts")?.parse::<i64>().ok()
        })
        .max()
        .unwrap_or(-1)
}

fn forget_behind(dir: &Path, n: i64) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().into_string().unwrap_or_default();
        if let Some(k) = name.strip_prefix('s').and_then(|r| r.strip_suffix(".ts")).and_then(|r| r.parse::<i64>().ok()) {
            if k < n - KEEP_BEHIND {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

#[cfg(unix)]
fn signal(child: &Child, sig: &str) {
    if let Some(pid) = child.id() {
        let _ = std::process::Command::new("kill").args([sig, &pid.to_string()]).status();
    }
}

#[cfg(unix)]
fn pause(child: &Child) {
    signal(child, "-STOP");
}

#[cfg(unix)]
fn resume(child: &Child) {
    signal(child, "-CONT");
}

#[cfg(not(unix))]
fn pause(_: &Child) {}

#[cfg(not(unix))]
fn resume(_: &Child) {}

/// The plain stream of an item, for ffmpeg and ffprobe on this machine.
pub fn internal_url(app: &App, item: Guid) -> String {
    let port = app.config.listen.port();
    format!("http://127.0.0.1:{port}{}/Videos/{item}/stream?static=true&api_key={}", app.config.base_url, app.internal)
}

/// The video playlist: every segment of the file, up front.
pub fn variant_playlist(duration: f64, query: &str) -> String {
    let count = (duration / SEGMENT).ceil().max(1.0) as i64;
    let mut s = format!("#EXTM3U\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:{}\n#EXT-X-MEDIA-SEQUENCE:0\n", SEGMENT.ceil() as i64);
    for i in 0..count {
        let len = (duration - i as f64 * SEGMENT).min(SEGMENT).max(0.1);
        s.push_str(&format!("#EXTINF:{len:.6},\nhls1/main/{i}.ts?{query}\n"));
    }
    s.push_str("#EXT-X-ENDLIST\n");
    s
}

/// The master playlist: every variant, best first, each its own video
/// playlist (the query with its size and bitrate).
pub fn master_playlist(variants: &[Params], probe: &Probe, query: &str) -> String {
    let mut s = String::from("#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-INDEPENDENT-SEGMENTS\n");
    for p in variants {
        let q = with_param(&with_param(query, "VideoBitrate", &p.video_bitrate.to_string()), "MaxHeight", &p.height.to_string());
        s.push_str(&format!(
            "#EXT-X-STREAM-INF:BANDWIDTH={},AVERAGE-BANDWIDTH={},RESOLUTION={}x{},CODECS=\"{},mp4a.40.2\"\nmain.m3u8?{q}\n",
            // What it averages: a player measuring a link that only just
            // carries the next rung up should take it.
            p.video_bitrate + AUDIO_BITRATE,
            p.video_bitrate + AUDIO_BITRATE,
            p.size(probe).0,
            p.size(probe).1,
            p.codecs(),
        ));
    }
    s
}

/// A query string with one parameter set (case ignored in its name).
pub fn with_param(query: &str, key: &str, value: &str) -> String {
    let mut parts: Vec<String> = query
        .split('&')
        .filter(|p| !p.is_empty() && !p.split('=').next().unwrap_or("").eq_ignore_ascii_case(key))
        .map(str::to_string)
        .collect();
    parts.push(format!("{key}={value}"));
    parts.join("&")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn probe() -> Probe {
        Probe::from_ffprobe(&json!({
            "format": {"duration": "600.5", "bit_rate": "9000000"},
            "streams": [
                {"index": 0, "codec_type": "video", "codec_name": "hevc", "width": 3840, "height": 2160, "pix_fmt": "yuv420p10le", "avg_frame_rate": "24000/1001"},
                {"index": 1, "codec_type": "audio", "codec_name": "dts", "channels": 6, "tags": {"language": "eng"}},
                {"index": 2, "codec_type": "audio", "codec_name": "aac", "channels": 2, "disposition": {"default": 1}},
                {"index": 3, "codec_type": "video", "codec_name": "mjpeg", "disposition": {"attached_pic": 1}}
            ]
        }))
    }

    #[test]
    fn probes_read() {
        let p = probe();
        let v = p.video.as_ref().unwrap();
        assert_eq!((v.codec.as_str(), v.height, v.bit_depth), ("hevc", 2160, Some(10)));
        assert_eq!(p.audio.len(), 2);
        assert_eq!(p.default_audio().unwrap().index, 2);
        assert_eq!(p.duration, 600.5);
    }

    #[test]
    fn decisions() {
        let p = probe();
        let profile = |v: &str, a: &str| json!({"DeviceProfile": {"DirectPlayProfiles": [{"Type": "Video", "Container": "mkv,mp4", "VideoCodec": v, "AudioCodec": a}]}});
        assert!(decide(&p, "mkv", &profile("h264,hevc", "aac"), None, None).direct);
        let d = decide(&p, "mkv", &profile("h264", "aac"), None, None);
        assert_eq!((d.direct, d.reasons.as_slice()), (false, &["VideoCodecNotSupported"][..]));
        let d = decide(&p, "mkv", &profile("hevc", "aac"), None, Some(1));
        assert_eq!(d.reasons, ["AudioCodecNotSupported"]);
        let d = decide(&p, "avi", &profile("hevc", "aac"), None, None);
        assert_eq!(d.reasons, ["ContainerNotSupported"]);
        let d = decide(&p, "mkv", &profile("hevc", "aac"), Some(4_000_000), None);
        assert_eq!(d.reasons, ["ContainerBitrateExceedsLimit"]);
        assert!(decide(&p, "mkv", &json!({}), None, None).direct);
    }

    #[test]
    fn sizes_follow_the_limit() {
        let p = probe();
        let id = Guid([1; 16]);
        assert_eq!(Params::for_limit(id, &p, 120_000_000, None, false).height, 1080);
        assert_eq!(Params::for_limit(id, &p, 4_000_000, None, false).height, 720);
        let small = Params::for_limit(id, &p, 1_000_000, None, false);
        assert_eq!((small.height, small.video_bitrate), (360, 700_000));
        assert_eq!(Params::for_limit(id, &p, 4_000_000, None, false).size(&p), (1280, 720));
    }

    #[test]
    fn ladders() {
        let p = probe();
        let top = Params::for_limit(Guid([1; 16]), &p, 120_000_000, None, false);
        let l = Params::ladder(&top, &p);
        assert_eq!(l.iter().map(|v| v.height).collect::<Vec<_>>(), [1080, 720, 480, 360]);
        let top = Params::for_limit(Guid([1; 16]), &p, 2_000_000, None, false);
        assert_eq!(Params::ladder(&top, &p).iter().map(|v| v.height).collect::<Vec<_>>(), [480, 360]);
        let m = master_playlist(&l, &p, "a=1&VideoBitrate=9&MaxHeight=1080");
        assert!(m.contains("RESOLUTION=1280x720"));
        assert!(m.contains("main.m3u8?a=1&VideoBitrate=3000000&MaxHeight=720\n"));
    }

    #[test]
    fn hevc_ladders() {
        let p = probe();
        let top = Params::for_limit(Guid([1; 16]), &p, 120_000_000, None, true);
        assert_eq!((top.height, top.video_bitrate), (2160, 9_000_000)); // the source's own bitrate
        let l = Params::ladder(&top, &p);
        assert_eq!(l.iter().map(|v| v.height).collect::<Vec<_>>(), [2160, 1080, 720, 480, 360]);
        assert!(master_playlist(&l, &p, "VideoCodec=hevc").contains("CODECS=\"hvc1.1.6.L150.B0,mp4a.40.2\""));
        let small = Params::for_limit(Guid([1; 16]), &p, 4_000_000, None, true);
        assert_eq!((small.height, small.video_bitrate), (1080, 3_500_000));
        let wide = Probe::from_ffprobe(&json!({"format": {"duration": "60"}, "streams": [
            {"index": 0, "codec_type": "video", "codec_name": "hevc", "width": 3840, "height": 2080}]}));
        assert_eq!(small.size(&wide), (1920, 1040));
        let top = Params::for_limit(Guid([1; 16]), &wide, 120_000_000, None, true);
        assert_eq!((top.height, top.size(&wide)), (2160, (3840, 2080)));
        let q = |k: &str| match k {
            "MaxHeight" => Some("1080".to_string()),
            "VideoBitrate" => Some("4000000".to_string()),
            "VideoCodec" => Some("hevc,h264".to_string()),
            _ => None,
        };
        assert!(Params::from_query(Guid([1; 16]), &q).unwrap().hevc);
        let body = json!({"DeviceProfile": {"TranscodingProfiles": [{"Type": "Video", "Container": "ts", "VideoCodec": "hevc,h264", "Protocol": "hls"}]}});
        assert!(decide(&p, "mkv", &body, None, None).hevc);
        assert!(!decide(&p, "mkv", &json!({}), None, None).hevc);
        let android = json!({"DeviceProfile": {
            "TranscodingProfiles": [{"Type": "Video", "Container": "ts", "VideoCodec": "h264", "Protocol": "hls"}],
            "DirectPlayProfiles": [{"Type": "Video", "Container": "mpegts", "VideoCodec": "mpeg4,h264,hevc"}]}});
        assert!(decide(&p, "mkv", &android, None, None).hevc);
    }

    #[test]
    fn playlists() {
        let s = variant_playlist(13.0, "a=1");
        assert!(s.contains("#EXTINF:6.000000,\nhls1/main/0.ts?a=1\n"));
        assert!(s.contains("#EXTINF:1.000000,\nhls1/main/2.ts?a=1\n#EXT-X-ENDLIST"));
    }
}
