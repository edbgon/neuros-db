//! Tags and duration of WMA (ASF) files.  lofty doesn't read ASF, and the
//! Neuros only needs a few fields, so this reads the ASF header directly.

use std::io::{Read, Seek, SeekFrom};

/// What the database needs from a WMA file.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct AsfInfo {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album_artist: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub track_no: Option<u32>,
    pub disc: Option<u32>,
    pub duration_secs: u32,
    /// Copy protected (the Neuros can't play it).
    pub drm: bool,
    /// Audio codec id (WAVEFORMATEX format tag), if found.
    pub codec: Option<u16>,
    /// WMA v2 encoder options (wEncodeOptions in the codec data), if present.
    pub enc_options: Option<u16>,
}

const HEADER: [u8; 16] = guid(0x75B22630, 0x668E, 0x11CF, [0xA6, 0xD9, 0x00, 0xAA, 0x00, 0x62, 0xCE, 0x6C]);
const FILE_PROPERTIES: [u8; 16] = guid(0x8CABDCA1, 0xA947, 0x11CF, [0x8E, 0xE4, 0x00, 0xC0, 0x0C, 0x20, 0x53, 0x65]);
const STREAM_PROPERTIES: [u8; 16] = guid(0xB7DC0791, 0xA9B7, 0x11CF, [0x8E, 0xE6, 0x00, 0xC0, 0x0C, 0x20, 0x53, 0x65]);
const AUDIO_MEDIA: [u8; 16] = guid(0xF8699E40, 0x5B4D, 0x11CF, [0xA8, 0xFD, 0x00, 0x80, 0x5F, 0x5C, 0x44, 0x2B]);
const CONTENT_DESCRIPTION: [u8; 16] =
    guid(0x75B22633, 0x668E, 0x11CF, [0xA6, 0xD9, 0x00, 0xAA, 0x00, 0x62, 0xCE, 0x6C]);
const EXT_CONTENT_DESCRIPTION: [u8; 16] =
    guid(0xD2D0A440, 0xE307, 0x11D2, [0x97, 0xF0, 0x00, 0xA0, 0xC9, 0x5E, 0xA8, 0x50]);
const CONTENT_ENCRYPTION: [u8; 16] = guid(0x2211B3FB, 0xBD23, 0x11D2, [0xB4, 0xB7, 0x00, 0xA0, 0xC9, 0x55, 0xFC, 0x6E]);
const EXT_CONTENT_ENCRYPTION: [u8; 16] =
    guid(0x298AE614, 0x2622, 0x4C17, [0xB9, 0x35, 0xDA, 0xE0, 0x7E, 0xE9, 0x28, 0x9C]);

/// Largest header read (cover art lives in it, so it can be big).
const MAX_HEADER: u64 = 16 << 20;

/// A GUID as stored in ASF: the first three fields little-endian.
const fn guid(a: u32, b: u16, c: u16, d: [u8; 8]) -> [u8; 16] {
    let a = a.to_le_bytes();
    let b = b.to_le_bytes();
    let c = c.to_le_bytes();
    [a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]]
}

fn u16_at(b: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?))
}

fn u64_at(b: &[u8], o: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(o..o + 8)?.try_into().ok()?))
}

/// UTF-16LE, stopping at a NUL; None if empty.
fn utf16(b: &[u8]) -> Option<String> {
    let units: Vec<u16> = b.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).take_while(|&u| u != 0).collect();
    let s = String::from_utf16_lossy(&units).trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// "3", "3/12" -> 3.
fn leading_number(s: &str) -> Option<u32> {
    let digits: String = s.trim().chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok().filter(|&n| n > 0)
}

pub fn read<R: Read + Seek + ?Sized>(r: &mut R) -> Result<AsfInfo, String> {
    r.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    let mut head = [0u8; 30];
    r.read_exact(&mut head).map_err(|_| "not a WMA file (too short)".to_string())?;
    if head[..16] != HEADER {
        return Err("not a WMA (ASF) file".into());
    }
    let size = u64_at(&head, 16).unwrap_or(0);
    if !(30..=MAX_HEADER).contains(&size) {
        return Err("WMA header has an unexpected size".into());
    }
    let mut body = vec![0u8; (size - 30) as usize];
    r.read_exact(&mut body).map_err(|_| "WMA header is cut short".to_string())?;
    Ok(parse_objects(&body))
}

fn parse_objects(body: &[u8]) -> AsfInfo {
    let mut info = AsfInfo::default();
    let mut track0: Option<u32> = None; // WM/Track is 0-based
    let mut pos = 0;
    while pos + 24 <= body.len() {
        let id = &body[pos..pos + 16];
        let len = u64_at(body, pos + 16).unwrap_or(0) as usize;
        if len < 24 || pos + len > body.len() {
            break;
        }
        let obj = &body[pos..pos + len];
        if id == FILE_PROPERTIES {
            // play duration (100 ns units) at 64, preroll (ms) at 80
            if let (Some(play), Some(preroll)) = (u64_at(obj, 64), u64_at(obj, 80)) {
                let secs = play as f64 / 1e7 - preroll as f64 / 1000.0;
                info.duration_secs = secs.max(0.0).round() as u32;
            }
        } else if id == STREAM_PROPERTIES {
            // stream type GUID at 24, type-specific data (WAVEFORMATEX) at 78
            if obj.get(24..40) == Some(&AUDIO_MEDIA[..]) && info.codec.is_none() {
                info.codec = u16_at(obj, 78);
                // WAVEFORMATEX is 18 bytes; WMA v2 codec data follows:
                // samples per block (4), encode options (2), super block align (4)
                if info.codec == Some(0x0161) && u16_at(obj, 94).is_some_and(|n| n >= 6) {
                    info.enc_options = u16_at(obj, 100);
                }
            }
        } else if id == CONTENT_DESCRIPTION {
            let lens: Vec<usize> = (0..5).map(|i| u16_at(obj, 24 + 2 * i).unwrap_or(0) as usize).collect();
            let mut o = 34;
            let mut fields = Vec::new();
            for l in &lens {
                fields.push(obj.get(o..o + l).and_then(utf16));
                o += l;
            }
            info.title = fields[0].take();
            info.artist = fields[1].take();
        } else if id == EXT_CONTENT_DESCRIPTION {
            let count = u16_at(obj, 24).unwrap_or(0);
            let mut o = 26;
            for _ in 0..count {
                let Some(nl) = u16_at(obj, o).map(|n| n as usize) else { break };
                let name = obj.get(o + 2..o + 2 + nl).and_then(utf16).unwrap_or_default();
                o += 2 + nl;
                let (Some(vt), Some(vl)) = (u16_at(obj, o), u16_at(obj, o + 2).map(|n| n as usize)) else { break };
                let Some(v) = obj.get(o + 4..o + 4 + vl) else { break };
                o += 4 + vl;
                let text = || match vt {
                    0 => utf16(v),
                    3 => u32_at(v, 0).map(|n| n.to_string()),
                    4 => u64_at(v, 0).map(|n| n.to_string()),
                    5 => u16_at(v, 0).map(|n| n.to_string()),
                    _ => None,
                };
                match name.as_str() {
                    "WM/AlbumTitle" => info.album = text(),
                    "WM/AlbumArtist" => info.album_artist = text(),
                    "WM/Genre" => info.genre = text(),
                    "WM/TrackNumber" => info.track_no = text().as_deref().and_then(leading_number),
                    "WM/Track" => track0 = text().and_then(|s| s.trim().parse().ok()),
                    "WM/PartOfSet" => info.disc = text().as_deref().and_then(leading_number),
                    _ => {}
                }
            }
        } else if id == CONTENT_ENCRYPTION || id == EXT_CONTENT_ENCRYPTION {
            info.drm = true;
        }
        pos += len;
    }
    if info.track_no.is_none() {
        info.track_no = track0.map(|n| n + 1);
    }
    if info.artist.is_none() {
        info.artist = info.album_artist.clone();
    }
    info
}

/// Why the Neuros won't play this WMA, if it won't.
pub fn unplayable(info: &AsfInfo) -> Option<&'static str> {
    if info.drm {
        return Some("copy protected (DRM) WMA; the Neuros can't play it");
    }
    match info.codec {
        Some(0x0162) => Some("WMA Pro; the Neuros only plays standard WMA"),
        Some(0x0163) => Some("WMA Lossless; the Neuros only plays standard WMA"),
        Some(0x000A) => Some("WMA Voice; the Neuros only plays standard WMA"),
        None => Some("no audio stream found"),
        // The Neuros decoder needs superframes (0x0002) and variable block
        // sizes (0x0004), as Microsoft's encoder writes; ffmpeg writes 0x0001.
        Some(0x0161) if info.enc_options.is_some_and(|o| o & 0x0006 != 0x0006) => Some(
            "WMA made by ffmpeg or a similar encoder; the Neuros decoder can't play it (re-encode with neuros-wma, or use MP3/Ogg)",
        ),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(id: [u8; 16], payload: &[u8]) -> Vec<u8> {
        let mut v = id.to_vec();
        v.extend_from_slice(&((24 + payload.len()) as u64).to_le_bytes());
        v.extend_from_slice(payload);
        v
    }

    fn wide(s: &str) -> Vec<u8> {
        let mut v: Vec<u8> = s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        v.extend_from_slice(&[0, 0]);
        v
    }

    fn sample(drm: bool, codec: u16) -> Vec<u8> {
        sample_opts(drm, codec, 0x000F)
    }

    fn sample_opts(drm: bool, codec: u16, opts: u16) -> Vec<u8> {
        // File properties: duration 3 min 25 s plus 3 s preroll.
        let mut fp = vec![0u8; 80];
        fp[40..48].copy_from_slice(&((208u64) * 10_000_000).to_le_bytes());
        fp[56..64].copy_from_slice(&3000u64.to_le_bytes());
        // Stream properties: audio, format tag at 78 (payload offset 54).
        let mut sp = vec![0u8; 82];
        sp[..16].copy_from_slice(&AUDIO_MEDIA);
        sp[54..56].copy_from_slice(&codec.to_le_bytes());
        sp[70..72].copy_from_slice(&10u16.to_le_bytes());
        sp[76..78].copy_from_slice(&opts.to_le_bytes());
        // Content description: title + author.
        let (t, a) = (wide("Song"), wide("Band"));
        let mut cd = Vec::new();
        for l in [t.len(), a.len(), 0, 0, 0] {
            cd.extend_from_slice(&(l as u16).to_le_bytes());
        }
        cd.extend_from_slice(&t);
        cd.extend_from_slice(&a);
        // Extended content description.
        let mut ecd = Vec::new();
        let items: [(&str, u16, Vec<u8>); 3] = [
            ("WM/AlbumTitle", 0, wide("Record")),
            ("WM/TrackNumber", 3, 7u32.to_le_bytes().to_vec()),
            ("WM/PartOfSet", 0, wide("2/2")),
        ];
        ecd.extend_from_slice(&(items.len() as u16).to_le_bytes());
        for (n, vt, v) in items {
            let n = wide(n);
            ecd.extend_from_slice(&(n.len() as u16).to_le_bytes());
            ecd.extend_from_slice(&n);
            ecd.extend_from_slice(&vt.to_le_bytes());
            ecd.extend_from_slice(&(v.len() as u16).to_le_bytes());
            ecd.extend_from_slice(&v);
        }
        let mut objs = [
            object(FILE_PROPERTIES, &fp),
            object(STREAM_PROPERTIES, &sp),
            object(CONTENT_DESCRIPTION, &cd),
            object(EXT_CONTENT_DESCRIPTION, &ecd),
        ]
        .concat();
        if drm {
            objs.extend(object(CONTENT_ENCRYPTION, &[0; 8]));
        }
        let mut f = HEADER.to_vec();
        f.extend_from_slice(&((30 + objs.len()) as u64).to_le_bytes());
        f.extend_from_slice(&[4, 0, 0, 0, 1, 2]);
        f.extend(objs);
        f.extend_from_slice(&[0; 64]); // data object follows
        f
    }

    #[test]
    fn reads_tags_and_duration() {
        let i = read(&mut std::io::Cursor::new(sample(false, 0x0161))).unwrap();
        assert_eq!(i.title.as_deref(), Some("Song"));
        assert_eq!(i.artist.as_deref(), Some("Band"));
        assert_eq!(i.album.as_deref(), Some("Record"));
        assert_eq!(i.track_no, Some(7));
        assert_eq!(i.disc, Some(2));
        assert_eq!(i.duration_secs, 205);
        assert_eq!(unplayable(&i), None);
    }

    #[test]
    fn flags_drm_and_pro() {
        let i = read(&mut std::io::Cursor::new(sample(true, 0x0161))).unwrap();
        assert!(unplayable(&i).unwrap().contains("DRM"));
        let i = read(&mut std::io::Cursor::new(sample(false, 0x0162))).unwrap();
        assert!(unplayable(&i).unwrap().contains("Pro"));
    }

    #[test]
    fn flags_ffmpeg_encoded() {
        let i = read(&mut std::io::Cursor::new(sample_opts(false, 0x0161, 0x0001))).unwrap();
        assert_eq!(i.enc_options, Some(0x0001));
        assert!(unplayable(&i).unwrap().contains("ffmpeg"));
        let i = read(&mut std::io::Cursor::new(sample_opts(false, 0x0161, 0x0003))).unwrap();
        assert!(unplayable(&i).is_some());
    }

    #[test]
    fn rejects_other_files() {
        assert!(read(&mut std::io::Cursor::new(b"RIFF....WAVEfmt ".repeat(4))).is_err());
    }
}
