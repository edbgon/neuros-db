//! Song maps for the bobris firmware's Song Map screen (Now Playing menu):
//! a loudness overview of each song, so the player can show the whole song
//! and jump to a spot by eye.
//!
//! The player can't decode a whole song fast enough, so the maps are made
//! here, from the PC copies, and written to `songmap.dat` in the root of
//! the Neuros.  Each map has [`COLS`] columns over the file's *bytes* (the
//! player jumps by byte position): the loudness (RMS) of the audio in that
//! part of the file.  Columns that hold only tags (ID3, cover art) are 0.
//!
//! `songmap.dat` (all numbers big-endian):
//!
//! ```text
//! header, 32 bytes: "NSMP", u16 version (1), u16 log2(slots), u16 COLS,
//!                   u16 entry bytes (ENTRY), zeros
//! slots:            ENTRY bytes each: u32 key hash, u32 size in 16-bit
//!                   words ((bytes + 1) / 2; 0 = empty slot),
//!                   u8 loudness[COLS] (0 = no audio, 1..255 = -48..0 dBFS)
//! ```
//!
//! A song's slot is `hash & (slots - 1)`, then the next ones (wrapping)
//! until the key matches or a slot is empty.  The key is the file size
//! plus a hash of its first 512 bytes, taken as the player reads them:
//! 256 16-bit words, the first byte in the high half, zeros past the end;
//! FNV-1a over the words.  So maps survive database rebuilds and renames,
//! and a file that was changed simply has no map until the next run.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::vfs::{self, Vfs};
use crate::{Error, Result};

/// Columns per map (the player's screen is 128 pixels wide).
pub const COLS: usize = 128;
/// Bytes per slot.
pub const ENTRY: usize = 8 + COLS;
/// The file in the Neuros root.
pub const FILE_NAME: &str = "songmap.dat";
const MAGIC: &[u8; 4] = b"NSMP";
const VERSION: u16 = 1;
const HEADER: usize = 32;
/// Loudness range of the map bytes: -RANGE_DB..0 dBFS -> 0..255.
const RANGE_DB: f32 = 48.0;

/// A file's key: (hash of its first 512 bytes, size in 16-bit words).
pub type Key = (u32, u32);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SongMap {
    pub loud: [u8; COLS],
}

/// The key of a file, from its first 512 bytes and its size.
pub fn key(r: &mut dyn vfs::ReadSeek, size: u64) -> std::io::Result<Key> {
    let mut b = [0u8; 512];
    r.seek(SeekFrom::Start(0))?;
    let mut n = 0;
    while n < b.len() {
        let k = r.read(&mut b[n..])?;
        if k == 0 {
            break;
        }
        n += k;
    }
    Ok((hash512(&b), size.div_ceil(2) as u32))
}

fn hash512(b: &[u8; 512]) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for w in b.chunks(2) {
        h ^= (w[0] as u32) << 8 | w[1] as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

/// A file for symphonia that remembers how far it has been read.  Reads are
/// cut to 2 KiB, so symphonia's read-ahead stays small and the position
/// after a packet is (within 2 KiB) where the packet ends.
struct Counting {
    f: std::io::BufReader<std::fs::File>,
    /// Absolute file position (for the columns).
    pos: Arc<AtomicU64>,
    /// Where symphonia's view of the file starts (past a tag it can't read).
    base: u64,
    len: u64,
}

impl Read for Counting {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = buf.len().min(2048);
        let k = self.f.read(&mut buf[..n])?;
        self.pos.fetch_add(k as u64, Ordering::Relaxed);
        Ok(k)
    }
}

impl Seek for Counting {
    fn seek(&mut self, p: SeekFrom) -> std::io::Result<u64> {
        let p = match p {
            SeekFrom::Start(x) => SeekFrom::Start(self.base + x),
            other => other,
        };
        let r = self.f.seek(p)?.max(self.base);
        self.pos.store(r, Ordering::Relaxed);
        Ok(r - self.base)
    }
}

impl symphonia::core::io::MediaSource for Counting {
    fn is_seekable(&self) -> bool {
        true
    }
    fn byte_len(&self) -> Option<u64> {
        Some(self.len - self.base)
    }
}

/// Decodes `path` and makes its map.  None if the format isn't supported
/// (WMA) or the file can't be decoded.
pub fn compute(path: &Path) -> Option<SongMap> {
    compute_from(path, 0).or_else(|| id3_len(path).and_then(|n| compute_from(path, n)))
}

/// Length of an ID3v2 tag at the start of the file (Symphonia rejects some,
/// e.g. v2.2 with cover art, so a second try starts after it).
fn id3_len(path: &Path) -> Option<u64> {
    let mut h = [0u8; 10];
    std::fs::File::open(path).ok()?.read_exact(&mut h).ok()?;
    if &h[0..3] != b"ID3" || h[6..10].iter().any(|b| b & 0x80 != 0) {
        return None;
    }
    let size = h[6..10].iter().fold(0u64, |a, &b| a << 7 | b as u64);
    Some(10 + size + if h[5] & 0x10 != 0 { 10 } else { 0 })
}

fn compute_from(path: &Path, start: u64) -> Option<SongMap> {
    use symphonia::core::codecs::audio::AudioDecoderOptions;
    use symphonia::core::formats::probe::Hint;
    use symphonia::core::formats::{FormatOptions, TrackType};
    use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
    use symphonia::core::meta::MetadataOptions;

    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    if len <= start {
        return None;
    }
    f.seek(SeekFrom::Start(start)).ok()?;
    let pos = Arc::new(AtomicU64::new(start));
    let src = Counting { f: std::io::BufReader::with_capacity(8192, f), pos: pos.clone(), base: start, len };
    let mss = MediaSourceStream::new(Box::new(src), MediaSourceStreamOptions { buffer_len: 64 * 1024 });
    let mut hint = Hint::new();
    if let Some(e) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(e);
    }
    let mut format =
        symphonia::default::get_probe().probe(&hint, mss, FormatOptions::default(), MetadataOptions::default()).ok()?;
    let track = format.default_track(TrackType::Audio)?;
    let track_id = track.id;
    let params = track.codec_params.as_ref()?.audio()?.clone();
    let mut decoder =
        symphonia::default::get_codecs().make_audio_decoder(&params, &AudioDecoderOptions::default()).ok()?;

    let mut sum = [0f64; COLS];
    let mut count = [0u64; COLS];
    let mut buf: Vec<f32> = Vec::new();
    let mut any = false;
    loop {
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            Err(symphonia::core::errors::Error::IoError(_)) => break,
            Err(_) => continue,
        };
        if packet.track_id != track_id {
            continue;
        }
        let at = pos.load(Ordering::Relaxed).min(len - 1);
        let col = ((at as u128 * COLS as u128) / len as u128) as usize;
        let audio = match decoder.decode(&packet) {
            Ok(a) => a,
            Err(symphonia::core::errors::Error::DecodeError(_)) => continue,
            Err(_) => break,
        };
        buf.resize(audio.samples_interleaved(), 0.0);
        audio.copy_to_slice_interleaved(&mut buf);
        for &s in &buf {
            sum[col] += (s as f64) * (s as f64);
        }
        count[col] += buf.len() as u64;
        any = true;
    }
    if !any {
        return None;
    }
    let mut m = SongMap { loud: [0; COLS] };
    for c in 0..COLS {
        if count[c] > 0 {
            let rms = (sum[c] / count[c] as f64).sqrt();
            let db = if rms > 0.0 { 20.0 * rms.log10() as f32 } else { -RANGE_DB };
            m.loud[c] = (((db + RANGE_DB) / RANGE_DB) * 254.0 + 1.0).round().clamp(1.0, 255.0) as u8;
        }
    }
    // Columns without audio between ones with audio are read-ahead gaps
    // (Ogg pages are read in bursts), not silence: copy the one before.
    let first = m.loud.iter().position(|&v| v > 0);
    let last = m.loud.iter().rposition(|&v| v > 0);
    if let (Some(f), Some(l)) = (first, last) {
        for c in f + 1..l {
            if m.loud[c] == 0 {
                m.loud[c] = m.loud[c - 1];
            }
        }
    }
    Some(m)
}

/// Reads `songmap.dat` from the Neuros root (empty if there is none).
pub fn read_table(vfs: &dyn Vfs) -> Result<HashMap<Key, SongMap>> {
    let out = HashMap::new();
    let Some(rel) = vfs::find_file_ci(vfs, "", FILE_NAME) else {
        return Ok(out);
    };
    Ok(parse_table(&vfs.read_file(&rel)?))
}

fn parse_table(d: &[u8]) -> HashMap<Key, SongMap> {
    let mut out = HashMap::new();
    if d.len() < HEADER || &d[0..4] != MAGIC {
        return out; // not ours or damaged: rewritten from scratch
    }
    let be16 = |i: usize| u16::from_be_bytes([d[i], d[i + 1]]);
    let be32 = |i: usize| u32::from_be_bytes([d[i], d[i + 1], d[i + 2], d[i + 3]]);
    if be16(4) != VERSION || be16(8) as usize != COLS || be16(10) as usize != ENTRY {
        return out;
    }
    let slots = 1usize << be16(6).min(24);
    for s in 0..slots {
        let o = HEADER + s * ENTRY;
        if o + ENTRY > d.len() {
            break;
        }
        let size = be32(o + 4);
        if size == 0 {
            continue;
        }
        let mut m = SongMap { loud: [0; COLS] };
        m.loud.copy_from_slice(&d[o + 8..o + 8 + COLS]);
        out.insert((be32(o), size), m);
    }
    out
}

/// The bytes of `songmap.dat` for these maps.
pub fn encode_table(maps: &HashMap<Key, SongMap>) -> Vec<u8> {
    // at most half full, so lookups on the player end after a step or two
    let mut log2 = 6u16;
    while (1usize << log2) < maps.len() * 2 {
        log2 += 1;
    }
    let slots = 1usize << log2;
    let mut d = vec![0u8; HEADER + slots * ENTRY];
    d[0..4].copy_from_slice(MAGIC);
    d[4..6].copy_from_slice(&VERSION.to_be_bytes());
    d[6..8].copy_from_slice(&log2.to_be_bytes());
    d[8..10].copy_from_slice(&(COLS as u16).to_be_bytes());
    d[10..12].copy_from_slice(&(ENTRY as u16).to_be_bytes());
    // sorted, so the same maps always give the same file
    let mut keys: Vec<&Key> = maps.keys().collect();
    keys.sort();
    for k in keys {
        let m = &maps[k];
        let mut s = k.0 as usize & (slots - 1);
        loop {
            let o = HEADER + s * ENTRY;
            if d[o + 4..o + 8] == [0, 0, 0, 0] {
                d[o..o + 4].copy_from_slice(&k.0.to_be_bytes());
                d[o + 4..o + 8].copy_from_slice(&k.1.to_be_bytes());
                d[o + 8..o + 8 + COLS].copy_from_slice(&m.loud);
                break;
            }
            s = (s + 1) & (slots - 1);
        }
    }
    d
}

/// Maps already made on this computer, by key (so a second run decodes
/// only new songs).  Same format as `songmap.dat`.
pub fn cache_file() -> std::path::PathBuf {
    crate::device::config_file("songmap-cache.dat")
}

fn read_cache() -> HashMap<Key, SongMap> {
    std::fs::read(cache_file()).map(|d| parse_table(&d)).unwrap_or_default()
}

fn write_cache(maps: &HashMap<Key, SongMap>) {
    let p = cache_file();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(&p, encode_table(maps));
}

#[derive(Debug, Default)]
pub struct Report {
    /// Songs with a map in the table now (of the pairs given).
    pub mapped: usize,
    /// Of those, decoded in this run (the rest came from the table or cache).
    pub decoded: usize,
    /// PC files that couldn't be decoded (WMA, damaged).
    pub failed: usize,
}

/// Makes maps for these (PC file, Neuros path) pairs and writes
/// `songmap.dat`, keeping the maps already in it.  Reads only the PC files
/// (the map is found on the player by the file's key).  Decodes
/// on all cores.  `progress(done, total)`: first over the pairs (reading
/// keys), then over the songs to decode.
pub fn update(
    vfs: &dyn Vfs,
    pairs: &[(std::path::PathBuf, String)],
    cancel: &std::sync::atomic::AtomicBool,
    mut progress: impl FnMut(usize, usize),
) -> Result<Report> {
    let mut table = read_table(vfs)?;
    let mut cache = read_cache();
    let mut rep = Report::default();
    let host_key = |p: &Path| -> Option<Key> {
        let mut f = std::fs::File::open(p).ok()?;
        let n = f.metadata().ok()?.len();
        key(&mut f, n).ok()
    };
    // 1: keys, from the PC copies only (reading the Neuros costs tens of ms
    // a file).  A Neuros copy that differs has another key, so the player
    // just finds no map for it.
    let mut todo: Vec<(Key, &Path)> = Vec::new();
    let mut queued = std::collections::HashSet::new();
    for (i, (host, _dev)) in pairs.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::Other("cancelled".into()));
        }
        progress(i, pairs.len());
        let Some(hk) = host_key(host) else { continue };
        match table.entry(hk) {
            std::collections::hash_map::Entry::Occupied(_) => rep.mapped += 1,
            std::collections::hash_map::Entry::Vacant(v) => {
                if let Some(m) = cache.get(&hk) {
                    v.insert(m.clone());
                    rep.mapped += 1;
                } else if queued.insert(hk) {
                    todo.push((hk, host));
                }
            }
        }
    }
    progress(pairs.len(), pairs.len());
    // 2: decode the rest on all cores
    if !todo.is_empty() {
        let next = std::sync::atomic::AtomicUsize::new(0);
        let done = std::sync::atomic::AtomicUsize::new(0);
        let results = std::sync::Mutex::new(Vec::new());
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        std::thread::scope(|sc| {
            for _ in 0..threads {
                sc.spawn(|| {
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= todo.len() || cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        let m = compute(todo[i].1);
                        results.lock().unwrap().push((todo[i].0, m));
                        done.fetch_add(1, Ordering::Relaxed);
                    }
                });
            }
            loop {
                let d = done.load(Ordering::Relaxed);
                progress(d, todo.len());
                if d >= todo.len() || (cancel.load(Ordering::Relaxed) && next.load(Ordering::Relaxed) >= threads) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        });
        let results = results.into_inner().unwrap();
        for (k, m) in results {
            match m {
                Some(m) => {
                    cache.insert(k, m.clone());
                    table.insert(k, m);
                    rep.decoded += 1;
                    rep.mapped += 1;
                }
                None => rep.failed += 1,
            }
        }
        // keep what was decoded even when cancelled
        write_cache(&cache);
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::Other("cancelled".into()));
        }
    }
    // 3: maps of songs no longer on the Neuros stay (a few hundred bytes
    // each); the player only finds maps by key.
    let rel = vfs::find_file_ci(vfs, "", FILE_NAME).unwrap_or_else(|| FILE_NAME.to_string());
    vfs.write_file(&rel, &encode_table(&table)).map_err(|e| Error::Other(format!("writing {FILE_NAME}: {e}")))?;
    Ok(rep)
}

/// The (PC file, Neuros path) pairs of a finished sync: every song that
/// is now on both, with the renames the write made.
pub fn sync_pairs(plan: &crate::sync::SyncPlan, report: &crate::WriteReport) -> Vec<(std::path::PathBuf, String)> {
    use crate::sync::SyncAction;
    let renamed: HashMap<&str, &str> = report.renamed.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    plan.entries
        .iter()
        .filter(|e| matches!(e.action, SyncAction::Copy | SyncAction::Update | SyncAction::Unchanged))
        .map(|e| (e.host.clone(), renamed.get(e.dest.as_str()).map_or_else(|| e.dest.clone(), |s| s.to_string())))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_matches_the_player() {
        // 256 words 0x0102 0x0304 ... as FAT_fread gives them
        let mut b = Vec::new();
        for i in 0..600u32 {
            b.push(i as u8);
        }
        let mut c = std::io::Cursor::new(b);
        let (h, s) = key(&mut c, 600).unwrap();
        let mut want: u32 = 0x811c_9dc5;
        for i in 0..256u32 {
            let w = ((2 * i) as u8 as u32) << 8 | (2 * i + 1) as u8 as u32;
            want ^= w;
            want = want.wrapping_mul(16777619);
        }
        assert_eq!((h, s), (want, 300));
        // odd size rounds up, short files are padded with zeros
        let mut c = std::io::Cursor::new(vec![1u8, 2, 3]);
        assert_eq!(key(&mut c, 3).unwrap().1, 2);
    }

    #[test]
    fn table_round_trip() {
        let mut maps = HashMap::new();
        for i in 0..100u32 {
            let mut m = SongMap { loud: [0; COLS] };
            m.loud[(i % 128) as usize] = 200;
            m.loud[5] = i as u8;
            // same low bits: they probe into the next slots
            maps.insert((i << 8, 1000 + i), m);
        }
        let d = encode_table(&maps);
        assert_eq!(parse_table(&d), maps);
    }
}
