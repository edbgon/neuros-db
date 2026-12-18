//! Synced lyrics for the bobris firmware's Lyrics screen (Now Playing
//! menu): the line being sung, with the ones around it.
//!
//! Lyrics come from the PC side of a sync, in this order:
//!
//! 1. an `.lrc` file next to the song (same name, `.lrc`),
//! 2. LRC text in the song's lyrics tag (`LYRICS` / `USLT`, when it has
//!    timestamps),
//! 3. optionally, LRCLIB (<https://lrclib.net>), looked up by artist,
//!    title, album and length.  Off unless asked for; answers (also "not
//!    found") are cached on this computer, so each song is asked once.
//!
//! They are written to `lyrics.dat` in the root of the Neuros, found by the
//! same file key as the song maps (see [`crate::songmap::key`]), so they
//! survive database rebuilds and renames.  Text is Latin-1 for firmware
//! with the accented fonts, else ASCII (see [`crate::charset`]).
//!
//! `lyrics.dat` (all numbers big-endian):
//!
//! ```text
//! header, 32 bytes: "NLYR", u16 version (1), u16 log2(slots),
//!                   u32 offset of the path index in 16-bit words (0 = none;
//!                   the player doesn't read it), zeros
//! slots:            12 bytes each: u32 key hash, u32 size in 16-bit words
//!                   (0 = empty slot), u32 offset of the song's block, in
//!                   16-bit words from the start of the file
//! block:            u16 lines n, u16 text bytes,
//!                   u16 time[n]      start of each line, 1/10 s, rising,
//!                   u16 start[n + 1] byte offset of each line in the text
//!                                    (start[n] = text bytes),
//!                   text, padded to a whole word
//! ```
//!
//! The path index, for neuros-db only (which songs have lyrics, without
//! reading every song): u32 count, then per song u32 key hash, u32 size in
//! words, u16 path bytes, the Neuros-relative path (UTF-8), padded to a word.
//!
//! Slots are probed as in `songmap.dat`: `hash & (slots - 1)`, then the next
//! ones (wrapping) until the key matches or a slot is empty.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use crate::songmap::Key;
use crate::vfs::{self, Vfs};
use crate::{Error, Result};

/// The file in the Neuros root.
pub const FILE_NAME: &str = "lyrics.dat";
const MAGIC: &[u8; 4] = b"NLYR";
const VERSION: u16 = 1;
const HEADER: usize = 32;
const SLOT: usize = 12;
/// Most lines a song keeps (the player loads the line table whole).
pub const MAX_LINES: usize = 250;
/// Longest line, in characters.
pub const MAX_LINE: usize = 160;
/// Lines start at most this late (u16 tenths of a second).
const MAX_TENTHS: u32 = 65_535;

/// One song's lyrics: (start in milliseconds, text), by start.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Lyrics {
    pub lines: Vec<(u32, String)>,
}

/// Parses LRC text: `[mm:ss.xx]` stamps (several may share a line),
/// `[offset:±ms]`, word stamps `<mm:ss.xx>` dropped, other tags ignored.
/// None if no line has a stamp.
pub fn parse_lrc(src: &str) -> Option<Lyrics> {
    let mut offset: i64 = 0;
    let mut out: Vec<(i64, String)> = Vec::new();
    for raw in src.lines() {
        let mut rest = raw.trim();
        let mut stamps = Vec::new();
        while let Some(body) = rest.strip_prefix('[') {
            let Some(end) = body.find(']') else { break };
            let tag = &body[..end];
            if let Some(t) = stamp_ms(tag) {
                stamps.push(t);
            } else if let Some(v) = tag.strip_prefix("offset:") {
                offset = v.trim().parse().unwrap_or(0);
            }
            rest = body[end + 1..].trim_start();
        }
        if stamps.is_empty() {
            continue;
        }
        let text = player_text(&strip_word_stamps(rest));
        for t in stamps {
            out.push((t, text.clone()));
        }
    }
    if out.is_empty() {
        return None;
    }
    out.sort_by_key(|l| l.0);
    // [offset:+n] makes the lyrics come n ms sooner
    let lines = out.into_iter().map(|(t, s)| ((t - offset).max(0) as u32, s)).collect();
    Some(Lyrics { lines })
}

/// "mm:ss", "mm:ss.x", "mm:ss.xx", "mm:ss.xxx" (also "mm:ss:xx") in ms.
fn stamp_ms(tag: &str) -> Option<i64> {
    let (m, s) = tag.split_once(':')?;
    let m: i64 = m.trim().parse().ok()?;
    let s = s.trim().replacen(':', ".", 1);
    let (whole, frac) = s.split_once('.').unwrap_or((&s, ""));
    if whole.is_empty() || !whole.bytes().all(|b| b.is_ascii_digit()) || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let sec: i64 = whole.parse().ok()?;
    let ms = match frac.len() {
        0 => 0,
        1 => frac.parse::<i64>().ok()? * 100,
        2 => frac.parse::<i64>().ok()? * 10,
        _ => frac[..3].parse::<i64>().ok()?,
    };
    Some((m * 60 + sec) * 1000 + ms)
}

fn strip_word_stamps(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        match rest[i..].find('>') {
            Some(j) if stamp_ms(&rest[i + 1..i + j]).is_some() => rest = &rest[i + j + 1..],
            _ => {
                out.push('<');
                rest = &rest[i + 1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Text for the player's fonts ([`crate::charset::player_text`]), at most
/// [`MAX_LINE`] characters.
pub fn player_text(s: &str) -> String {
    crate::charset::player_text(s).chars().take(MAX_LINE).collect()
}

/// A line's bytes in `lyrics.dat`: Latin-1, or ASCII without `accents`
/// (which can make it longer: æ -> ae), at most [`MAX_LINE`].
fn line_bytes(s: &str, accents: bool) -> Vec<u8> {
    let mut b = crate::charset::encode(&crate::charset::fold(s, accents));
    b.truncate(MAX_LINE);
    b
}

/// The bytes of one song's block.
fn encode_block(l: &Lyrics, accents: bool) -> Vec<u8> {
    let lines = &l.lines[..l.lines.len().min(MAX_LINES)];
    let mut text = Vec::new();
    let mut starts = Vec::with_capacity(lines.len() + 1);
    for (_, s) in lines {
        starts.push(text.len() as u16);
        text.extend_from_slice(&line_bytes(s, accents));
    }
    starts.push(text.len() as u16);
    let mut b = Vec::new();
    b.extend_from_slice(&(lines.len() as u16).to_be_bytes());
    b.extend_from_slice(&(text.len() as u16).to_be_bytes());
    for (t, _) in lines {
        b.extend_from_slice(&((*t / 100).min(MAX_TENTHS) as u16).to_be_bytes());
    }
    for s in starts {
        b.extend_from_slice(&s.to_be_bytes());
    }
    b.extend_from_slice(&text);
    if b.len() % 2 == 1 {
        b.push(0);
    }
    b
}

fn decode_block(d: &[u8]) -> Option<Lyrics> {
    let w = |i: usize| -> Option<u16> { d.get(2 * i..2 * i + 2).map(|b| u16::from_be_bytes([b[0], b[1]])) };
    let n = w(0)? as usize;
    let tb = w(1)? as usize;
    let text_at = 2 * (2 + n + n + 1);
    let text = d.get(text_at..text_at + tb)?;
    let mut lines = Vec::with_capacity(n);
    for i in 0..n {
        let t = w(2 + i)? as u32 * 100;
        let a = w(2 + n + i)? as usize;
        let b = w(2 + n + i + 1)? as usize;
        lines.push((t, crate::charset::decode(text.get(a..b)?)));
    }
    Some(Lyrics { lines })
}

/// The bytes of `lyrics.dat` for these songs (no path index).
pub fn encode_table(songs: &HashMap<Key, Lyrics>, accents: bool) -> Vec<u8> {
    encode_with_paths(songs, &HashMap::new(), accents)
}

/// The bytes of `lyrics.dat` with the path index of the songs in `paths`
/// (Neuros-relative paths; entries for songs not in `songs` are left out).
/// `accents`: Latin-1 text for the bobris fonts, else ASCII.
pub fn encode_with_paths(songs: &HashMap<Key, Lyrics>, paths: &HashMap<Key, String>, accents: bool) -> Vec<u8> {
    let mut log2 = 4u16;
    while (1usize << log2) < songs.len() * 2 {
        log2 += 1;
    }
    let slots = 1usize << log2;
    let mut keys: Vec<&Key> = songs.keys().collect();
    keys.sort();
    let mut table = vec![[0u32; 3]; slots];
    let mut blocks = Vec::new();
    let data_at = (HEADER + slots * SLOT) / 2;
    for k in keys {
        let block = encode_block(&songs[k], accents);
        let mut s = k.0 as usize & (slots - 1);
        while table[s][1] != 0 {
            s = (s + 1) & (slots - 1);
        }
        table[s] = [k.0, k.1.max(1), (data_at + blocks.len() / 2) as u32];
        blocks.extend_from_slice(&block);
    }
    let mut out = Vec::with_capacity(HEADER + slots * SLOT + blocks.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&VERSION.to_be_bytes());
    out.extend_from_slice(&log2.to_be_bytes());
    out.resize(HEADER, 0);
    for e in table {
        for v in e {
            out.extend_from_slice(&v.to_be_bytes());
        }
    }
    out.extend_from_slice(&blocks);
    let mut idx: Vec<(&Key, &String)> = paths.iter().filter(|(k, _)| songs.contains_key(k)).collect();
    if !idx.is_empty() {
        idx.sort();
        let at = (out.len() / 2) as u32;
        out[8..12].copy_from_slice(&at.to_be_bytes());
        out.extend_from_slice(&(idx.len() as u32).to_be_bytes());
        for (k, p) in idx {
            let b = p.as_bytes();
            let b = &b[..b.len().min(u16::MAX as usize)];
            out.extend_from_slice(&k.0.to_be_bytes());
            out.extend_from_slice(&k.1.to_be_bytes());
            out.extend_from_slice(&(b.len() as u16).to_be_bytes());
            out.extend_from_slice(b);
            if b.len() % 2 == 1 {
                out.push(0);
            }
        }
    }
    out
}

/// The path index of `lyrics.dat` bytes (empty if it has none).
pub fn parse_paths(d: &[u8]) -> HashMap<Key, String> {
    let mut out = HashMap::new();
    if d.len() < HEADER || &d[..4] != MAGIC {
        return out;
    }
    let u = |i: usize| -> Option<u32> { d.get(i..i + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]])) };
    let Some(at) = u(8).map(|w| 2 * w as usize).filter(|&a| a > 0) else { return out };
    let Some(n) = u(at) else { return out };
    let mut i = at + 4;
    for _ in 0..n {
        let (Some(h), Some(sz)) = (u(i), u(i + 4)) else { break };
        let Some(len) = d.get(i + 8..i + 10).map(|b| u16::from_be_bytes([b[0], b[1]]) as usize) else { break };
        let Some(p) = d.get(i + 10..i + 10 + len) else { break };
        out.insert((h, sz), String::from_utf8_lossy(p).into_owned());
        i += 10 + len + len % 2;
    }
    out
}

/// Neuros-relative paths (lower case, without a drive) of the songs that
/// have lyrics in the Neuros's `lyrics.dat`, as far as its index knows.
pub fn paths_with_lyrics(vfs: &dyn Vfs) -> std::collections::HashSet<String> {
    let Some(rel) = vfs::find_file_ci(vfs, "", FILE_NAME) else { return Default::default() };
    let Ok(d) = vfs.read_file(&rel) else { return Default::default() };
    let songs = parse_table(&d);
    parse_paths(&d).into_iter().filter(|(k, _)| songs.contains_key(k)).map(|(_, p)| norm_path(&p)).collect()
}

/// "C:/MUSIC/A.mp3", "MUSIC/a.mp3", "/MUSIC/a.mp3" -> "music/a.mp3".
pub fn norm_path(p: &str) -> String {
    let p = p.replace('\\', "/");
    let p = if p.len() > 2 && p.as_bytes()[1] == b':' { &p[2..] } else { &p[..] };
    p.trim_start_matches('/').to_lowercase()
}

/// Reads the songs back from `lyrics.dat` bytes (empty if not one).
pub fn parse_table(d: &[u8]) -> HashMap<Key, Lyrics> {
    let mut out = HashMap::new();
    if d.len() < HEADER || &d[..4] != MAGIC || u16::from_be_bytes([d[4], d[5]]) != VERSION {
        return out;
    }
    let log2 = u16::from_be_bytes([d[6], d[7]]);
    if log2 > 24 {
        return out;
    }
    let u = |i: usize| -> Option<u32> { d.get(i..i + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]])) };
    for s in 0..(1usize << log2) {
        let at = HEADER + s * SLOT;
        let (Some(h), Some(size), Some(off)) = (u(at), u(at + 4), u(at + 8)) else { break };
        if size == 0 {
            continue;
        }
        if let Some(l) = d.get(2 * off as usize..).and_then(decode_block) {
            out.insert((h, size), l);
        }
    }
    out
}

/// Reads `lyrics.dat` from the Neuros root (empty if there is none).
pub fn read_table(vfs: &dyn Vfs) -> Result<HashMap<Key, Lyrics>> {
    Ok(read_all(vfs)?.0)
}

/// The songs and the path index of the Neuros's `lyrics.dat`.
pub fn read_all(vfs: &dyn Vfs) -> Result<(HashMap<Key, Lyrics>, HashMap<Key, String>)> {
    let Some(rel) = vfs::find_file_ci(vfs, "", FILE_NAME) else { return Ok(Default::default()) };
    let d = vfs.read_file(&rel).map_err(|e| Error::Other(format!("reading {FILE_NAME}: {e}")))?;
    Ok((parse_table(&d), parse_paths(&d)))
}

fn write_all(vfs: &dyn Vfs, songs: &HashMap<Key, Lyrics>, paths: &HashMap<Key, String>, accents: bool) -> Result<()> {
    let rel = vfs::find_file_ci(vfs, "", FILE_NAME).unwrap_or_else(|| FILE_NAME.to_string());
    vfs.write_file(&rel, &encode_with_paths(songs, paths, accents))
        .map_err(|e| Error::Other(format!("writing {FILE_NAME}: {e}")))
}

// ---------------------------------------------------------------------------
// Sources on the PC

/// The `.lrc` next to a song, any case of the extension.
pub fn sidecar(song: &Path) -> Option<PathBuf> {
    let stem = song.file_stem()?.to_str()?;
    let dir = song.parent()?;
    for ext in ["lrc", "LRC", "Lrc"] {
        let p = dir.join(format!("{stem}.{ext}"));
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn read_text(p: &Path) -> Option<String> {
    let b = std::fs::read(p).ok()?;
    let b = b.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&b);
    Some(match std::str::from_utf8(b) {
        Ok(s) => s.to_string(),
        // not UTF-8: Latin-1, as older lyric tools wrote it
        Err(_) => b.iter().map(|&c| c as char).collect(),
    })
}

/// Song facts LRCLIB matches on, unsanitised.
#[derive(Debug, Clone, Default)]
pub struct SongInfo {
    pub artist: String,
    pub title: String,
    pub album: String,
    pub secs: u32,
    /// LRC text in the song's lyrics tag, if it has stamps.
    pub tag_lrc: Option<String>,
}

/// Artist, title, album, length and lyrics tag of a PC file (lofty;
/// nothing for WMA).
pub fn song_info(p: &Path) -> Option<SongInfo> {
    use lofty::prelude::*;
    let f = lofty::read_from_path(p).ok()?;
    let mut i = SongInfo { secs: f.properties().duration().as_secs_f64().round() as u32, ..Default::default() };
    if let Some(tag) = f.primary_tag().or_else(|| f.first_tag()) {
        i.artist = tag.artist().map(|s| s.trim().to_string()).unwrap_or_default();
        i.title = tag.title().map(|s| s.trim().to_string()).unwrap_or_default();
        i.album = tag.album().map(|s| s.trim().to_string()).unwrap_or_default();
        i.tag_lrc =
            tag.get_string(lofty::tag::ItemKey::Lyrics).filter(|s| parse_lrc(s).is_some()).map(|s| s.to_string());
    }
    Some(i)
}

// ---------------------------------------------------------------------------
// LRCLIB

/// A song LRCLIB has synced lyrics for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub artist: String,
    pub title: String,
    pub album: String,
    pub secs: u32,
    pub lrc: String,
    /// LRCLIB's own match for the song (artist, title, album, length).
    pub exact: bool,
    /// Same title / artist as the song (ignoring case, accents,
    /// punctuation and "(Remastered)"-style additions).
    pub title_match: bool,
    pub artist_match: bool,
}

impl Candidate {
    fn from_record(r: &serde_json::Value, s: &SongInfo, exact: bool) -> Option<Candidate> {
        let st = |k: &str| r.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let lrc = st("syncedLyrics");
        parse_lrc(&lrc)?;
        let (title, artist) = (st("trackName"), st("artistName"));
        let (nt, na) = (norm_name(&s.title), norm_name(&s.artist));
        let ca = norm_name(&artist);
        Some(Candidate {
            title_match: norm_name(&title) == nt,
            artist_match: !na.is_empty() && (ca == na || ca.contains(&na) || na.contains(&ca)),
            artist,
            title,
            album: st("albumName"),
            secs: r.get("duration").and_then(|v| v.as_f64()).unwrap_or(0.0).round() as u32,
            lrc,
            exact,
        })
    }

    /// Good enough to pick without asking: LRCLIB's own match, or same
    /// title and artist, and the length within 3 s.
    pub fn likely(&self, secs: u32) -> bool {
        (self.exact || (self.title_match && self.artist_match)) && self.secs.abs_diff(secs) <= 3
    }
}

/// A title or artist for comparing: ASCII, lower case, without bracketed
/// additions ("(Remastered)", "[Live]"), " - 2011 Remaster" tails or
/// "feat. X", punctuation as spaces.
pub fn norm_name(s: &str) -> String {
    let a = deunicode::deunicode(s).to_lowercase();
    let mut out = String::new();
    let mut depth = 0;
    for c in a.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = (depth - 1).max(0),
            _ if depth > 0 => {}
            _ => out.push(c),
        }
    }
    for cut in [" - ", " feat. ", " feat ", " ft. ", " featuring "] {
        if let Some(i) = out.find(cut).filter(|&i| i > 0) {
            out.truncate(i);
        }
    }
    let out: String = out.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { ' ' }).collect();
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Best candidates first: LRCLIB's own match, then same title, then same
/// artist, then closest length.
pub fn rank(c: &mut [Candidate], secs: u32) {
    c.sort_by_key(|c| (!c.exact, !c.title_match, !c.artist_match, c.secs.abs_diff(secs)));
}

impl Candidate {
    /// The first sung lines, for a preview.
    pub fn preview(&self, n: usize) -> String {
        parse_lrc(&self.lrc)
            .map(|l| {
                l.lines.iter().filter(|x| !x.1.is_empty()).take(n).map(|x| x.1.clone()).collect::<Vec<_>>().join("\n")
            })
            .unwrap_or_default()
    }
}

/// LRCLIB's answer for a song.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Online {
    Synced(String),
    /// No lyrics there (or only unsynced ones, or an instrumental).
    None,
}

/// Paces requests (LRCLIB asks for one at a time with a pause; ~90 a
/// minute for a client that names itself) and honours Retry-After.
pub struct LrcLib {
    agent: ureq::Agent,
    ua: String,
    next: Instant,
    gap: Duration,
    base: String,
    /// Pauses before retrying a dropped connection or timeout.
    net_retry: Vec<Duration>,
}

impl Default for LrcLib {
    fn default() -> Self {
        Self::new()
    }
}

impl LrcLib {
    pub fn new() -> Self {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(30)))
            .build()
            .into();
        LrcLib {
            agent,
            ua: format!("neuros-db/{} (https://github.com/edbgon/neuros-db)", env!("CARGO_PKG_VERSION")),
            next: Instant::now(),
            gap: Duration::from_millis(700),
            base: "https://lrclib.net".into(),
            net_retry: [2, 5, 15, 30].map(Duration::from_secs).to_vec(),
        }
    }

    fn wait(&mut self, cancel: &AtomicBool) -> Result<()> {
        while Instant::now() < self.next {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Other("cancelled".into()));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(())
    }

    /// One GET to LRCLIB: the body, or Ok(None) on 404.  Paced, and
    /// waits out "busy" answers (Retry-After plus up to ~30 % jitter).
    fn call(&mut self, path: &str, params: &[(&str, String)], cancel: &AtomicBool) -> Result<Option<String>> {
        let mut net_tries = 0;
        let mut busy_tries = 0;
        while busy_tries < 5 {
            self.wait(cancel)?;
            let mut req = self.agent.get(format!("{}{path}", self.base)).header("User-Agent", &self.ua);
            for (k, v) in params {
                req = req.query(k, v);
            }
            let r = req.call();
            self.next = Instant::now() + self.gap;
            let mut r = match r {
                Ok(r) => r,
                Err(e) => {
                    if net_tries >= self.net_retry.len() {
                        return Err(Error::Other(format!("LRCLIB: {e}")));
                    }
                    self.next = Instant::now() + self.net_retry[net_tries];
                    net_tries += 1;
                    continue;
                }
            };
            match r.status().as_u16() {
                200 => {
                    let body = r.body_mut().read_to_string().map_err(|e| Error::Other(format!("LRCLIB: {e}")))?;
                    return Ok(Some(body));
                }
                // not there, or LRCLIB can't answer this query (a 4xx
                // other than "busy"): the same as not found
                c @ 400..=499 if c != 429 => return Ok(None),
                429 | 503 => {
                    let secs = r
                        .headers()
                        .get("Retry-After")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.trim().parse::<u64>().ok())
                        .unwrap_or(10);
                    let jitter = SystemTime::now()
                        .duration_since(SystemTime::UNIX_EPOCH)
                        .map_or(0, |d| d.subsec_millis()) as u64
                        * 3
                        / 10;
                    self.next = Instant::now() + Duration::from_millis(secs * 1000 + secs * jitter);
                    busy_tries += 1;
                }
                c => return Err(Error::Other(format!("LRCLIB: HTTP {c}"))),
            }
        }
        Err(Error::Other("LRCLIB keeps saying it is busy; try again later".into()))
    }

    /// One `/api/get`.  Ok(None) = not there.
    fn get_once(&mut self, s: &SongInfo, album: bool, cancel: &AtomicBool) -> Result<Option<serde_json::Value>> {
        let mut q =
            vec![("artist_name", s.artist.clone()), ("track_name", s.title.clone()), ("duration", s.secs.to_string())];
        if album && !s.album.is_empty() {
            q.push(("album_name", s.album.clone()));
        }
        match self.call("/api/get", &q, cancel)? {
            Some(b) => serde_json::from_str(&b).map(Some).map_err(|e| Error::Other(format!("LRCLIB: {e}"))),
            None => Ok(None),
        }
    }

    /// Songs with synced lyrics that could be this one, best first, at
    /// most 10: LRCLIB's own match for artist, title, album and length (as
    /// a sync asks), then its search by title and artist, then (only if
    /// that found nothing with this title) "artist title" as free text.
    /// LRCLIB's search also matches album names, so for a title track it
    /// brings the whole album; the ranking puts the same title first.
    pub fn search(&mut self, s: &SongInfo, cancel: &AtomicBool) -> Result<Vec<Candidate>> {
        let mut out: Vec<Candidate> = Vec::new();
        let add = |out: &mut Vec<Candidate>, c: Option<Candidate>| {
            if let Some(c) = c
                && !out.iter().any(|o| o.lrc == c.lrc)
            {
                out.push(c);
            }
        };
        let mut exact = self.get_once(s, true, cancel)?;
        if exact.is_none() && !s.album.is_empty() {
            exact = self.get_once(s, false, cancel)?;
        }
        if let Some(r) = exact.as_ref() {
            add(&mut out, Candidate::from_record(r, s, true));
        }
        let tries: [Vec<(&str, String)>; 2] = [
            vec![("track_name", s.title.clone()), ("artist_name", s.artist.clone())],
            vec![("q", format!("{} {}", s.artist, s.title).trim().to_string())],
        ];
        for q in tries {
            if let Some(body) = self.call("/api/search", &q, cancel)? {
                let v: serde_json::Value =
                    serde_json::from_str(&body).map_err(|e| Error::Other(format!("LRCLIB: {e}")))?;
                for r in v.as_array().into_iter().flatten() {
                    add(&mut out, Candidate::from_record(r, s, false));
                }
            }
            if out.iter().any(|c| c.exact || c.title_match) {
                break;
            }
        }
        rank(&mut out, s.secs);
        out.truncate(10);
        Ok(out)
    }

    /// Synced lyrics for a song: with its album first, then without (the
    /// same recording is often filed under another album).
    pub fn lookup(&mut self, s: &SongInfo, cancel: &AtomicBool) -> Result<Online> {
        let mut v = self.get_once(s, true, cancel)?;
        if v.is_none() && !s.album.is_empty() {
            v = self.get_once(s, false, cancel)?;
        }
        Ok(match v.as_ref().and_then(|v| v.get("syncedLyrics")).and_then(|v| v.as_str()) {
            Some(lrc) if parse_lrc(lrc).is_some() => Online::Synced(lrc.to_string()),
            _ => Online::None,
        })
    }
}

/// LRCLIB answers already had, one file per song key:
/// `<hash>-<size>.lrc` (found) or `.none` (not found; asked again after
/// [`RETRY_DAYS`]).
pub fn cache_dir() -> PathBuf {
    crate::device::config_file("lyrics-cache")
}

/// Songs in a row LRCLIB couldn't be asked about (each after its retries)
/// before a run gives up.
pub const MAX_FAILED_IN_ROW: usize = 5;

/// Days before a song LRCLIB didn't have is asked for again (it fills
/// gaps over time).
pub const RETRY_DAYS: u64 = 30;

fn cache_name(k: Key, ext: &str) -> PathBuf {
    cache_dir().join(format!("{:08x}-{:08x}.{ext}", k.0, k.1))
}

/// Days before a song whose lookup failed (server error, timeout) is
/// asked again; a run that stops because LRCLIB or the network is down
/// doesn't count these.
pub const FAIL_RETRY_DAYS: u64 = 7;

/// Whether this cache file exists and is younger than `days`.
fn fresh(p: &Path, days: u64) -> bool {
    std::fs::metadata(p)
        .ok()
        .and_then(|m| m.modified().ok())
        .is_some_and(|t| t.elapsed().unwrap_or_default() < Duration::from_secs(days * 86_400))
}

/// Some(Some(lrc)) found, Some(None) recently not found or failed, None
/// never asked (or long enough ago to ask again).
fn cache_get(k: Key) -> Option<Option<String>> {
    if let Some(s) = read_text(&cache_name(k, "lrc")) {
        return Some(Some(s));
    }
    (fresh(&cache_name(k, "none"), RETRY_DAYS) || fresh(&cache_name(k, "fail"), FAIL_RETRY_DAYS)).then_some(None)
}

/// Marks a song whose lookup failed (or, `false`, takes the mark away).
fn cache_fail(k: Key, failed: bool) {
    if failed {
        let _ = std::fs::create_dir_all(cache_dir());
        let _ = std::fs::write(cache_name(k, "fail"), b"");
    } else {
        let _ = std::fs::remove_file(cache_name(k, "fail"));
    }
}

fn cache_put(k: Key, a: &Online) {
    let _ = std::fs::create_dir_all(cache_dir());
    let _ = std::fs::remove_file(cache_name(k, "fail"));
    match a {
        Online::Synced(s) => {
            let _ = std::fs::write(cache_name(k, "lrc"), s);
            let _ = std::fs::remove_file(cache_name(k, "none"));
        }
        Online::None => {
            let _ = std::fs::write(cache_name(k, "none"), b"");
        }
    }
}

/// Puts these lyrics on the Neuros for these songs ((path on the Neuros,
/// e.g. `C:/MUSIC/a.mp3`, LRC text)): into `lyrics.dat` and into this
/// computer's cache, so later syncs keep them.  Returns how many were set.
/// `accents`: Latin-1 text for the bobris fonts, else ASCII.
pub fn set_lyrics(vfs: &dyn Vfs, items: &[(String, String)], accents: bool) -> Result<usize> {
    use std::io::{Seek, SeekFrom};
    let (mut table, mut paths) = read_all(vfs)?;
    let mut n = 0;
    for (dev, lrc) in items {
        let Some(l) = parse_lrc(lrc) else { continue };
        let rel = dev.get(2..).filter(|_| dev.as_bytes().get(1) == Some(&b':')).unwrap_or(dev).trim_start_matches('/');
        let rel = vfs::resolve_file_ci(vfs, rel).unwrap_or_else(|| rel.to_string());
        let mut f = vfs.open_read(&rel).map_err(|e| Error::Other(format!("reading {dev}: {e}")))?;
        let size = f.seek(SeekFrom::End(0)).map_err(|e| Error::Other(format!("reading {dev}: {e}")))?;
        let k = crate::songmap::key(&mut *f, size).map_err(|e| Error::Other(format!("reading {dev}: {e}")))?;
        cache_put(k, &Online::Synced(lrc.clone()));
        table.insert(k, l);
        paths.insert(k, rel);
        n += 1;
    }
    write_all(vfs, &table, &paths, accents)?;
    Ok(n)
}

// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
pub struct Report {
    /// Songs (of the pairs given) with lyrics in `lyrics.dat` now.
    pub with_lyrics: usize,
    pub from_files: usize,
    pub from_tags: usize,
    /// From LRCLIB, in this run or from the cache.
    pub from_lrclib: usize,
    /// Asked LRCLIB in this run.
    pub asked: usize,
    /// Of the pairs, songs with no synced lyrics anywhere.
    pub missing: usize,
    /// Songs LRCLIB couldn't be asked about (server errors or network
    /// trouble, even after retrying); asked again after [`FAIL_RETRY_DAYS`].
    pub failed: usize,
}

/// Finds lyrics for these (PC file, Neuros path) pairs and writes
/// `lyrics.dat`, keeping songs already in it that the pairs don't cover.
/// `online`: also ask LRCLIB for songs with no local lyrics.  `accents`:
/// Latin-1 text for the bobris fonts, else ASCII.
/// `progress(done, total)` over the pairs.  When cancelled while asking
/// LRCLIB, what was found so far is still written.
pub fn update(
    vfs: &dyn Vfs,
    pairs: &[(PathBuf, String)],
    online: bool,
    accents: bool,
    cancel: &AtomicBool,
    mut progress: impl FnMut(usize, usize),
) -> Result<Report> {
    let (mut table, mut paths) = read_all(vfs)?;
    let mut rep = Report::default();
    let mut lib = online.then(LrcLib::new);
    let mut stopped = None;
    // songs failed in a row (marked; unmarked again if the run stops
    // because LRCLIB or the network is down)
    let mut streak: Vec<Key> = Vec::new();
    for (i, (host, dev)) in pairs.iter().enumerate() {
        progress(i, pairs.len());
        if cancel.load(Ordering::Relaxed) {
            stopped = Some(Error::Other("cancelled".into()));
            break;
        }
        let Some(k) = std::fs::File::open(host)
            .ok()
            .and_then(|mut f| f.metadata().ok().map(|m| m.len()).and_then(|n| crate::songmap::key(&mut f, n).ok()))
        else {
            continue;
        };
        paths.insert(k, dev.clone());
        // 1: an .lrc next to the song
        if let Some(l) = sidecar(host).and_then(|p| read_text(&p)).and_then(|s| parse_lrc(&s)) {
            table.insert(k, l);
            rep.from_files += 1;
            rep.with_lyrics += 1;
            continue;
        }
        let info = song_info(host);
        // 2: the lyrics tag
        if let Some(l) = info.as_ref().and_then(|i| i.tag_lrc.as_deref()).and_then(parse_lrc) {
            table.insert(k, l);
            rep.from_tags += 1;
            rep.with_lyrics += 1;
            continue;
        }
        // 3: LRCLIB (cached)
        let mut found = None;
        match cache_get(k) {
            Some(Some(s)) => found = parse_lrc(&s),
            Some(None) => {}
            None => {
                if let (Some(lib), Some(info)) = (lib.as_mut(), info.as_ref())
                    && !info.artist.is_empty()
                    && !info.title.is_empty()
                    && info.secs > 0
                {
                    rep.asked += 1;
                    match lib.lookup(info, cancel) {
                        Ok(a) => {
                            cache_put(k, &a);
                            if let Online::Synced(s) = a {
                                found = parse_lrc(&s);
                            }
                        }
                        Err(e) => {
                            // stopped by the user: stop
                            if cancel.load(Ordering::Relaxed) {
                                stopped = Some(e);
                                break;
                            }
                            // LRCLIB/the network is down (several songs in a
                            // row failed): stop, nothing marked; else skip
                            // this song for FAIL_RETRY_DAYS
                            streak.push(k);
                            cache_fail(k, true);
                            if streak.len() >= MAX_FAILED_IN_ROW {
                                for &f in &streak {
                                    cache_fail(f, false);
                                }
                                rep.failed -= streak.len() - 1;
                                stopped = Some(e);
                                break;
                            }
                            rep.failed += 1;
                            continue;
                        }
                    }
                    streak.clear();
                }
            }
        }
        match found {
            Some(l) => {
                table.insert(k, l);
                rep.from_lrclib += 1;
                rep.with_lyrics += 1;
            }
            None => {
                // lyrics that were there before (an .lrc since removed) go
                table.remove(&k);
                rep.missing += 1;
            }
        }
    }
    progress(pairs.len(), pairs.len());
    write_all(vfs, &table, &paths, accents)?;
    match stopped {
        Some(e) => Err(e),
        None => Ok(rep),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lrc_parsing() {
        let src = "[ar:Somebody]\n[offset:+200]\n[00:12.34]First line\n[00:05.00][01:00.5]Chorus  <00:05.20>with\u{2019}words\n\
                   [00:20]\nno stamp here\n[1:02.345]Last";
        let l = parse_lrc(src).unwrap();
        assert_eq!(
            l.lines,
            vec![
                (4800, "Chorus with'words".into()),
                (12140, "First line".into()),
                (19800, String::new()),
                (60300, "Chorus with'words".into()),
                (62145, "Last".into()),
            ]
        );
        assert!(parse_lrc("just text\n[ar:x]").is_none());
    }

    #[test]
    fn table_round_trip() {
        let mut songs = HashMap::new();
        for i in 0..40u32 {
            let lines = (0..(i % 7)).map(|j| (j * 1500 + i * 100, format!("line {j} of {i}"))).collect();
            songs.insert((i << 8, 500 + i), Lyrics { lines });
        }
        let d = encode_table(&songs, true);
        assert_eq!(parse_table(&d), songs);
    }

    #[test]
    fn update_from_sidecar_files() {
        let pc = tempfile::tempdir().unwrap();
        let dev = tempfile::tempdir().unwrap();
        // two "songs" (any bytes: the key only hashes them), one with an .lrc
        let a = pc.path().join("a.mp3");
        let b = pc.path().join("b.ogg");
        std::fs::write(&a, vec![1u8; 3000]).unwrap();
        std::fs::write(&b, vec![2u8; 4000]).unwrap();
        std::fs::write(pc.path().join("a.LRC"), "\u{feff}[00:01.00]Hello\n[00:03.50]World\n").unwrap();
        let vfs = crate::vfs::StdVfs::new(dev.path());
        let never = AtomicBool::new(false);
        let pairs = vec![(a.clone(), "C:/MUSIC/a.mp3".to_string()), (b.clone(), "C:/MUSIC/b.ogg".to_string())];
        let r = update(&vfs, &pairs, false, true, &never, |_, _| {}).unwrap();
        assert_eq!((r.with_lyrics, r.from_files, r.missing, r.asked), (1, 1, 1, 0));
        let t = read_table(&vfs).unwrap();
        let ka = crate::songmap::key(&mut std::fs::File::open(&a).unwrap(), 3000).unwrap();
        assert_eq!(t[&ka].lines, vec![(1000, "Hello".into()), (3500, "World".into())]);
        // the .lrc removed: the song's lyrics go on the next run
        std::fs::remove_file(pc.path().join("a.LRC")).unwrap();
        update(&vfs, &pairs, false, true, &never, |_, _| {}).unwrap();
        assert!(read_table(&vfs).unwrap().is_empty());
    }

    #[test]
    fn path_index() {
        let mut songs = HashMap::new();
        let mut paths = HashMap::new();
        for i in 0..5u32 {
            songs.insert((i, 10 + i), Lyrics { lines: vec![(i * 1000, format!("l{i}"))] });
            paths.insert((i, 10 + i), format!("MUSIC/Some Artist/song {i}.mp3"));
        }
        paths.insert((99, 99), "MUSIC/gone.mp3".into()); // no lyrics: left out
        let d = encode_with_paths(&songs, &paths, true);
        assert_eq!(parse_table(&d), songs);
        paths.remove(&(99, 99));
        assert_eq!(parse_paths(&d), paths);
        assert!(parse_paths(&encode_table(&songs, true)).is_empty());
        assert_eq!(norm_path("C:/MUSIC/Some Artist/Song 1.MP3"), "music/some artist/song 1.mp3");
    }

    #[test]
    fn set_lyrics_on_device_files() {
        let dev = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dev.path().join("MUSIC")).unwrap();
        std::fs::write(dev.path().join("MUSIC/x.mp3"), vec![7u8; 2000]).unwrap();
        let vfs = crate::vfs::StdVfs::new(dev.path());
        let n = set_lyrics(
            &vfs,
            &[("C:/music/X.mp3".into(), "[00:01.00]Hi\n".into()), ("C:/MUSIC/x.mp3".into(), "no stamps".into())],
            true,
        )
        .unwrap();
        assert_eq!(n, 1);
        let have = paths_with_lyrics(&vfs);
        assert!(have.contains("music/x.mp3"), "{have:?}");
        let k = crate::songmap::key(&mut std::fs::File::open(dev.path().join("MUSIC/x.mp3")).unwrap(), 2000).unwrap();
        assert_eq!(read_table(&vfs).unwrap()[&k].lines, vec![(1000, "Hi".into())]);
        let _ = std::fs::remove_file(cache_name(k, "lrc"));
    }

    #[test]
    fn title_tracks_rank_by_title() {
        assert_eq!(norm_name("Blue Sky (2011 Remastered) - Live"), "blue sky");
        assert_eq!(norm_name("Caf\u{e9} Song feat. Someone"), "cafe song");
        let s = SongInfo {
            artist: "The Band".into(),
            title: "Blue Sky".into(),
            album: "Blue Sky".into(),
            secs: 200,
            tag_lrc: None,
        };
        let rec = |t: &str, a: &str, d: f64| {
            serde_json::json!({"trackName": t, "artistName": a, "albumName": "Blue Sky", "duration": d,
                               "syncedLyrics": format!("[00:01.00]{t}")})
        };
        // the album's other songs, one closer in length than the title track
        let mut c: Vec<Candidate> = [
            rec("Other Song", "The Band", 200.0),
            rec("Blue Sky (Remastered)", "The Band", 203.0),
            rec("Third", "The Band", 199.0),
        ]
        .iter()
        .filter_map(|r| Candidate::from_record(r, &s, false))
        .collect();
        rank(&mut c, 200);
        assert_eq!(c[0].title, "Blue Sky (Remastered)");
        assert!(c[0].likely(200));
        assert!(!c[1].likely(200), "another song of the album is not picked by itself");
    }

    #[test]
    fn block_layout() {
        let l = Lyrics { lines: vec![(1230, "ab".into()), (4560, "cde".into())] };
        let b = encode_block(&l, true);
        // n, bytes, times (tenths), starts, text padded
        assert_eq!(b, vec![0, 2, 0, 5, 0, 12, 0, 45, 0, 0, 0, 2, 0, 5, b'a', b'b', b'c', b'd', b'e', 0]);
    }

    #[test]
    fn accented_lines() {
        let l = parse_lrc("[00:01.00]Blå  bær – søt\n[00:02.00]a\u{30A}l").unwrap();
        assert_eq!(l.lines, vec![(1000, "Blå bær - søt".into()), (2000, "ål".into())]);
        let one = |accents| {
            let mut m = HashMap::new();
            m.insert((1, 2), l.clone());
            parse_table(&encode_table(&m, accents))[&(1, 2)].lines.clone()
        };
        assert_eq!(one(true), l.lines);
        assert_eq!(one(false), vec![(1000, "Bla baer - sot".into()), (2000, "al".into())]);
        // one byte per letter on the player
        assert_eq!(encode_block(&Lyrics { lines: vec![(0, "æ".into())] }, true)[10..11], [0xE6]);
        // folding can lengthen a line (æ -> ae): still at most MAX_LINE bytes
        assert_eq!(line_bytes(&"æ".repeat(MAX_LINE), false).len(), MAX_LINE);
    }
}

#[cfg(test)]
mod retry_tests {
    use super::*;
    use std::io::{Read as _, Write as _};

    /// A local server: the first `drops` connections are closed at once
    /// (like "Peer disconnected"), the rest answer 404.
    fn server(drops: usize) -> (String, std::thread::JoinHandle<()>) {
        server_with(drops, "404 Not Found")
    }

    /// The same, answering with this status.
    fn server_with(drops: usize, status: &'static str) -> (String, std::thread::JoinHandle<()>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let h = std::thread::spawn(move || {
            for (n, c) in l.incoming().enumerate() {
                let Ok(mut c) = c else { break };
                if n < drops {
                    drop(c);
                    continue;
                }
                let mut b = [0u8; 4096];
                let _ = c.read(&mut b);
                let _ = c.write_all(
                    format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes(),
                );
                if n > 20 {
                    break;
                }
            }
        });
        (url, h)
    }

    fn lib(url: String) -> LrcLib {
        let mut l = LrcLib::new();
        l.base = url;
        l.gap = Duration::from_millis(1);
        l.net_retry = vec![Duration::from_millis(10); 4];
        l
    }

    #[test]
    fn dropped_connections_are_retried() {
        let (url, _h) = server(2);
        let s = SongInfo { artist: "A".into(), title: "B".into(), album: String::new(), secs: 100, tag_lrc: None };
        let never = AtomicBool::new(false);
        assert_eq!(lib(url).lookup(&s, &never).unwrap(), Online::None);
    }

    #[test]
    fn a_query_lrclib_rejects_is_not_found() {
        // remembered like "not found" (30 days), not asked again every sync
        let (url, _h) = server_with(0, "400 Bad Request");
        let s = SongInfo { artist: "A".into(), title: "B".into(), album: "C".into(), secs: 100, tag_lrc: None };
        let never = AtomicBool::new(false);
        assert_eq!(lib(url).lookup(&s, &never).unwrap(), Online::None);
    }

    #[test]
    fn a_server_error_fails() {
        let (url, _h) = server_with(0, "500 Internal Server Error");
        let s = SongInfo { artist: "A".into(), title: "B".into(), album: String::new(), secs: 100, tag_lrc: None };
        let never = AtomicBool::new(false);
        assert!(lib(url).lookup(&s, &never).is_err());
    }

    #[test]
    fn fail_marks_expire() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("x.fail");
        assert!(!fresh(&p, FAIL_RETRY_DAYS));
        std::fs::write(&p, b"").unwrap();
        assert!(fresh(&p, FAIL_RETRY_DAYS));
        let old = std::time::SystemTime::now() - Duration::from_secs((FAIL_RETRY_DAYS + 1) * 86_400);
        std::fs::File::options().write(true).open(&p).unwrap().set_modified(old).unwrap();
        assert!(!fresh(&p, FAIL_RETRY_DAYS));
    }

    #[test]
    fn a_dead_server_fails_after_the_retries() {
        let (url, _h) = server(1000);
        let s = SongInfo { artist: "A".into(), title: "B".into(), album: String::new(), secs: 100, tag_lrc: None };
        let never = AtomicBool::new(false);
        assert!(lib(url).lookup(&s, &never).is_err());
    }
}

#[cfg(test)]
mod online_tests {
    use super::*;

    /// Asks LRCLIB for a real song that has synced lyrics there (none is
    /// named in this repo).  Network:
    /// `LRCLIB_TEST_SONG="artist|title|album|seconds" cargo test -p neuros-core -- --ignored lrclib`.
    #[test]
    #[ignore]
    fn lrclib_live() {
        let Ok(v) = std::env::var("LRCLIB_TEST_SONG") else {
            eprintln!("LRCLIB_TEST_SONG not set; skipped");
            return;
        };
        let f: Vec<&str> = v.split('|').collect();
        assert_eq!(f.len(), 4, "artist|title|album|seconds");
        let secs: u32 = f[3].parse().unwrap();
        let s = SongInfo { artist: f[0].into(), title: f[1].into(), album: f[2].into(), secs, tag_lrc: None };
        let never = AtomicBool::new(false);
        let mut lib = LrcLib::new();
        let a = lib.lookup(&s, &never).unwrap();
        let Online::Synced(lrc) = a else { panic!("not found") };
        let l = parse_lrc(&lrc).unwrap();
        assert!(l.lines.len() > 10, "{l:?}");
        let c = lib.search(&s, &never).unwrap();
        assert!(!c.is_empty() && c[0].secs.abs_diff(secs) <= 2, "{c:?}");
        assert!(!c[0].preview(2).is_empty());
        // a song that isn't there: two requests (with and without album), None
        let s = SongInfo {
            artist: "Nobody Zzqx".into(),
            title: "Never Written Qqzx".into(),
            album: "Nope".into(),
            secs: 200,
            tag_lrc: None,
        };
        let t = Instant::now();
        assert_eq!(lib.lookup(&s, &never).unwrap(), Online::None);
        assert!(t.elapsed() >= Duration::from_millis(700), "paced");
    }
}
