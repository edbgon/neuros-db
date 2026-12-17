//! The player's character set.
//!
//! Neuros's fonts stop at ASCII 0x7D; anything else shows as a space.  The
//! bobris firmware from 2.29-bobris11 (and the edbgon development builds it
//! comes from) also draws the Latin-1 letters (ÆØÅ, ÄÖÜ, é, ñ, ç, ß, ...)
//! plus `~`, `¡` and `¿`, one byte each, in ISO 8859-1.
//!
//! Text is kept in the Latin-1 form ([`player_text`]) and turned into bytes
//! when written: as Latin-1 when the player can draw it ("accents" on),
//! otherwise folded to ASCII ([`fold`]).  File names and matching keys stay
//! ASCII ([`ascii_text`]).
//!
//! Sorting follows the firmware's `_char_sorting_table` (DB/DB__compare.c),
//! which the player uses to find where a record belongs: letters ignore case
//! and accents, Æ/Ä, Ø/Ö and Å come after Z (Norwegian/Danish order).

/// Firmware versions that draw Latin-1: bobris release 11 and later, and
/// the edbgon development builds.
pub const ACCENTS_RELEASE: u32 = 11;

/// Does this firmware version string (version.txt) draw Latin-1 letters?
/// Returns (yes, why).
pub fn firmware_accents(version: Option<&str>) -> (bool, String) {
    let Some(v) = version.map(str::trim).filter(|v| !v.is_empty()) else {
        return (false, "firmware version unknown".into());
    };
    let l = v.to_ascii_lowercase();
    if let Some(i) = l.find("bobris") {
        let n: String = l[i + 6..].chars().take_while(char::is_ascii_digit).collect();
        return match n.parse::<u32>() {
            Ok(n) if n >= ACCENTS_RELEASE => (true, format!("firmware {v} has the fonts")),
            _ => (false, format!("firmware {v} is older than bobris{ACCENTS_RELEASE}")),
        };
    }
    if l.contains("edbgon") {
        return (true, format!("firmware {v} is a bobris development build"));
    }
    (false, format!("firmware {v} shows ASCII only"))
}

/// Can the bobris fonts draw this character?
pub fn drawable(c: char) -> bool {
    matches!(c, ' '..='~' | '¡' | '¿') || (('\u{C0}'..='\u{FF}').contains(&c) && c != '×' && c != '÷')
}

/// Latin-1 letters written as a base letter and a combining mark (as some
/// taggers and macOS file names do): mark, base letters, the letters made.
const MARKS: [(char, &str, &str); 7] = [
    ('\u{300}', "AEIOUaeiou", "ÀÈÌÒÙàèìòù"),
    ('\u{301}', "AEIOUYaeiouy", "ÁÉÍÓÚÝáéíóúý"),
    ('\u{302}', "AEIOUaeiou", "ÂÊÎÔÛâêîôû"),
    ('\u{303}', "ANOano", "ÃÑÕãñõ"),
    ('\u{308}', "AEIOUaeiouy", "ÄËÏÖÜäëïöüÿ"),
    ('\u{30A}', "Aa", "Åå"),
    ('\u{327}', "Cc", "Çç"),
];

fn composed(base: char, mark: char) -> Option<char> {
    let (_, bases, made) = MARKS.iter().find(|m| m.0 == mark)?;
    made.chars().nth(bases.chars().position(|b| b == base)?)
}

/// Join base letter + combining mark into the Latin-1 letter where there is one.
fn compose(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if let Some(l) = it.peek().and_then(|&m| composed(c, m)) {
            out.push(l);
            it.next();
        } else {
            out.push(c);
        }
    }
    out
}

/// Text as the player can show it: letters the bobris fonts have are kept,
/// everything else becomes ASCII (deunicode), control characters `_`,
/// whitespace single spaces.
pub fn player_text(s: &str) -> String {
    let mut t = String::with_capacity(s.len());
    for c in compose(s).chars() {
        if drawable(c) {
            t.push(c);
        } else if c.is_whitespace() {
            t.push(' ');
        } else if c.is_control() {
            t.push('_');
        } else {
            let mut buf = [0u8; 4];
            for d in deunicode::deunicode(c.encode_utf8(&mut buf)).chars() {
                t.push(if (' '..='~').contains(&d) { d } else { '_' });
            }
        }
    }
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// ASCII only: for file names, matching keys and players without the fonts.
pub fn ascii_text(s: &str) -> String {
    let t = deunicode::deunicode(&compose(s));
    let cleaned: String = t
        .chars()
        .map(|c| {
            if (' '..='~').contains(&c) {
                c
            } else if c.is_whitespace() {
                ' '
            } else {
                '_'
            }
        })
        .collect();
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// [`player_text`] when the player has the fonts, else [`ascii_text`].
pub fn fold(s: &str, accents: bool) -> String {
    if accents { player_text(s) } else { ascii_text(s) }
}

/// Latin-1 bytes; characters past U+00FF (never in [`player_text`]) as `?`.
pub fn encode(s: &str) -> Vec<u8> {
    s.chars().map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?')).collect()
}

/// Latin-1 bytes to text.
pub fn decode(b: &[u8]) -> String {
    b.iter().map(|&b| char::from(b)).collect()
}

/// The firmware's sort weight per byte (DB__compare.c `_char_sorting_table`).
#[rustfmt::skip]
pub const SORT_WEIGHT: [u8; 256] = [
    0x00, 0x06, 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x01, 0x02, 0x24, 0x25, 0x03, 0x0F, 0x10,
    0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1A, 0x1B, 0x1C, 0x1D, 0x1E, 0x1F, 0x20,
    0x04, 0x26, 0x27, 0x28, 0x29, 0x2A, 0x2B, 0x22, 0x2C, 0x2D, 0x2E, 0x40, 0x2F, 0x23, 0x30, 0x31,
    0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4A, 0x4B, 0x4C, 0x4D, 0x32, 0x33, 0x41, 0x42, 0x33, 0x34,
    0x35, 0x4E, 0x50, 0x52, 0x54, 0x56, 0x58, 0x5A, 0x5C, 0x5E, 0x60, 0x62, 0x64, 0x66, 0x68, 0x6A,
    0x6C, 0x6E, 0x70, 0x72, 0x74, 0x76, 0x78, 0x7A, 0x7C, 0x7E, 0x80, 0x36, 0x37, 0x38, 0x39, 0x3A,
    0x3B, 0x4E, 0x50, 0x52, 0x54, 0x56, 0x58, 0x5A, 0x5C, 0x5E, 0x60, 0x62, 0x64, 0x66, 0x68, 0x6A,
    0x6C, 0x6E, 0x70, 0x72, 0x74, 0x76, 0x78, 0x7A, 0x7C, 0x7E, 0x80, 0x3C, 0x3D, 0x3E, 0x3F, 0x21,
    0x05, 0x07, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8A, 0x8B, 0x8C, 0x8D, 0x8E, 0x8F,
    0x90, 0x91, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9A, 0x9B, 0x9C, 0x9D, 0x9E, 0x9F,
    0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6, 0xA7, 0xA8, 0xA9, 0xAA, 0xAB, 0xAC, 0xAD, 0xAE, 0xAF,
    0xB0, 0xB1, 0xB2, 0xB3, 0xB4, 0xB5, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xBB, 0xBC, 0xBD, 0xBE, 0xBF,
    0x4E, 0x4E, 0x4E, 0x4E, 0x82, 0x86, 0x82, 0x52, 0x56, 0x56, 0x56, 0x56, 0x5E, 0x5E, 0x5E, 0x5E,
    0x54, 0x68, 0x6A, 0x6A, 0x6A, 0x6A, 0x84, 0xD7, 0x84, 0x76, 0x76, 0x76, 0x76, 0x7E, 0x74, 0x72,
    0x4E, 0x4E, 0x4E, 0x4E, 0x82, 0x86, 0x82, 0x52, 0x56, 0x56, 0x56, 0x56, 0x5E, 0x5E, 0x5E, 0x5E,
    0x54, 0x68, 0x6A, 0x6A, 0x6A, 0x6A, 0x84, 0xF7, 0x84, 0x76, 0x76, 0x76, 0x76, 0x7E, 0x74, 0x7E,
];

/// Sort key in the player's order (see the module notes).
pub fn collate(s: &str) -> Vec<u8> {
    encode(s).into_iter().map(|b| SORT_WEIGHT[b as usize]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_latin1_letters() {
        assert_eq!(player_text("Blåbær  Øl – Café “x”"), "Blåbær Øl - Café \"x\"");
        assert_eq!(player_text("Ελλάδα"), "Ellada");
        assert_eq!(player_text("a\u{30A}ngstro\u{308}m"), "ångström");
        assert_eq!(player_text("×÷"), "x/");
        assert_eq!(ascii_text("Blåbær Øl"), "Blabaer Ol");
        assert_eq!(fold("Señor", false), "Senor");
        assert_eq!(fold("Señor", true), "Señor");
    }

    #[test]
    fn bytes_round_trip() {
        let s = "Ærøskøbing ÿ ¿¡";
        assert_eq!(encode(s).len(), s.chars().count());
        assert_eq!(decode(&encode(s)), s);
        assert_eq!(encode("Å"), vec![0xC5]);
    }

    #[test]
    fn sorts_like_the_player() {
        let mut v = vec!["Åse", "Zorn", "ære", "Ørn", "Édith", "Ebba", "Ägget", "Öl", "earl"];
        v.sort_by_key(|s| collate(s));
        assert_eq!(v, ["earl", "Ebba", "Édith", "Zorn", "Ägget", "ære", "Öl", "Ørn", "Åse"]);
        assert_eq!(collate("k"), collate("K"));
    }

    #[test]
    fn compose_table_is_right() {
        for (mark, bases, made) in MARKS {
            assert_eq!(bases.chars().count(), made.chars().count());
            for (b, l) in bases.chars().zip(made.chars()) {
                assert_eq!(compose(&format!("{b}{mark}")), l.to_string());
                assert!(drawable(l));
            }
        }
    }

    #[test]
    fn firmware_versions() {
        assert!(firmware_accents(Some("2.29-bobris11")).0);
        assert!(firmware_accents(Some("2.29-edbgon1")).0);
        assert!(!firmware_accents(Some("2.29-bobris10")).0);
        assert!(!firmware_accents(Some("2.28")).0);
        assert!(!firmware_accents(None).0);
    }
}
