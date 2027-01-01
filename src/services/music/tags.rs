//! What a song file says about itself: title, artist, album, lyrics and picture, how long it lasts and at what
//! bitrate (PHP: `AudioTags`).
//!
//! MP3 (ID3v2.2 to 2.4, then ID3v1) and M4A (the iTunes atoms). A length in a file is only a claim: each is checked
//! against the bytes that are there, and a field that makes no sense is left out.

use crate::services::pcre::{Part, Pcre, basename, cut, re, trim};
use encoding_rs::{WINDOWS_1252, WINDOWS_1256};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

pub const MP3: &str = "mp3";
pub const M4A: &str = "m4a";

/// Tags and the M4A index are read into memory whole, up to this.
const MAX_INDEX: u64 = 32 * 1024 * 1024;

const BITRATES_V1: [u32; 15] = [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320];
const BITRATES_V2: [u32; 15] = [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];

/// The first of the kinds ID3v1 numbered, which is what files hold.
const GENRES: [&str; 58] = [
    "Blues",
    "Classic Rock",
    "Country",
    "Dance",
    "Disco",
    "Funk",
    "Grunge",
    "Hip-Hop",
    "Jazz",
    "Metal",
    "New Age",
    "Oldies",
    "Other",
    "Pop",
    "R&B",
    "Rap",
    "Reggae",
    "Rock",
    "Techno",
    "Industrial",
    "Alternative",
    "Ska",
    "Death Metal",
    "Pranks",
    "Soundtrack",
    "Euro-Techno",
    "Ambient",
    "Trip-Hop",
    "Vocal",
    "Jazz+Funk",
    "Fusion",
    "Trance",
    "Classical",
    "Instrumental",
    "Acid",
    "House",
    "Game",
    "Sound Clip",
    "Gospel",
    "Noise",
    "Alternative Rock",
    "Bass",
    "Soul",
    "Punk",
    "Space",
    "Meditative",
    "Instrumental Pop",
    "Instrumental Rock",
    "Ethnic",
    "Gothic",
    "Darkwave",
    "Techno-Industrial",
    "Electronic",
    "Pop-Folk",
    "Eurodance",
    "Dream",
    "Southern Rock",
    "Comedy",
];

/// Domains that song sites write into titles; ".me" and the like only ever after a name.
macro_rules! site {
    () => {
        r"(?:https?://)?(?:www\.)?[a-z0-9][a-z0-9-]{1,40}\.(?:com|ir|net|org|info|me|co|top|xyz|site|biz|pro|club|fun|mobi|tv|music)\b(?:/\S*)?"
    };
}

/// A song file. Texts are clean, `duration` is in milliseconds, `bitrate` in kbit/s.
#[derive(Debug, Clone, Default)]
pub struct Tags {
    pub format: &'static str,
    pub duration: i64,
    pub bitrate: i64,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub lyrics: Option<String>,
    /// The bytes of the embedded picture.
    pub picture: Option<Vec<u8>>,
}

impl Tags {
    /// What [other] knows and this does not.
    fn fill(&mut self, other: Tags) {
        self.title = self.title.take().or(other.title);
        self.artist = self.artist.take().or(other.artist);
        self.album = self.album.take().or(other.album);
        self.genre = self.genre.take().or(other.genre);
        self.lyrics = self.lyrics.take().or(other.lyrics);
        self.picture = self.picture.take().or(other.picture);
    }

    fn cleaned(mut self) -> Self {
        let clean = |text: Option<String>| text.and_then(|text| name(&text));
        self.title = clean(self.title);
        self.artist = clean(self.artist);
        self.album = clean(self.album);
        self.genre = self.genre.and_then(|text| genre(&text));
        self.lyrics = self.lyrics.and_then(|text| lyrics(&text));
        self
    }
}

/// The song at [path], or nothing when it is not an MP3 or M4A sound file.
pub fn read(path: &Path) -> Option<Tags> {
    read_from(&mut File::open(path).ok()?)
}

pub fn read_from(file: &mut (impl Read + Seek)) -> Option<Tags> {
    let size = file.seek(SeekFrom::End(0)).ok()?;
    let head = bytes_at(file, 0, 12);
    if head.len() < 12 {
        return None;
    }
    let found = if &head[4..8] == b"ftyp" {
        m4a(file, size)
    } else {
        mp3(file, size)
    };
    found.map(Tags::cleaned)
}

/// Up to [length] bytes from [at] on.
fn bytes_at(file: &mut (impl Read + Seek), at: u64, length: u64) -> Vec<u8> {
    let mut bytes = Vec::new();
    if file.seek(SeekFrom::Start(at)).is_ok() {
        // What could be read before an error is what there is.
        let _ = file.take(length).read_to_end(&mut bytes);
    }
    bytes
}

/// Title and artist out of a file name such as "01. Artist - Song (www.site.com) 320.mp3".
pub fn from_name(file: &str) -> (Option<String>, Option<String>) {
    let file = file.replace('\\', "/");
    let text = re!(r"(?i)\.(?:mp3|m4a|aac|mp4)$").swap(basename(&file), "");
    let text = text.replace(['_', '+'], " ");
    let text = re!(r"(?i)[\(\[\s\-]+(?:64|96|128|192|256|320)\s*(?:kbps|kb|k)?\s*[\)\]]?\s*$").swap(&text, "");
    let text = re!(r"^\s*\d{1,3}\s*[-.)]\s*(?=\S)").swap(&text, "");
    let mut text = without_sites(&text);
    // Sites also write names with dashes for spaces: "Mohsen-Yeganeh-Behet".
    if !text.contains(char::is_whitespace) {
        text = text.replace('-', " ");
    }
    if let Some(dash) = re!(r"\s+[-–—]\s+").find(&text).ok().flatten()
        && let (Some(artist), Some(title)) = (name(&text[..dash.start()]), name(&text[dash.end()..]))
    {
        return (Some(title), Some(artist));
    }
    (name(&text), None)
}

// ── Text ───────────────────────────────────────────────────────────────────

/// A title, artist or album as people read it, or nothing when it says nothing.
pub fn name(text: &str) -> Option<String> {
    let text = without_sites(text);
    // Control characters, and the invisible marks that change its direction.
    let text =
        re!(r"[\x{0000}-\x{001F}\x{007F}\x{200E}\x{200F}\x{202A}-\x{202E}\x{2066}-\x{2069}\x{FEFF}]+").swap(&text, " ");
    let text = bare(&text, "|~_");
    let empty =
        re!(r"(?i)^(?:<?unknown>?(?: artist| album)?|untitled|track ?\d+|various artists?|no (?:title|artist))$");
    (!text.is_empty() && !empty.has(&text)).then(|| cut(&text, 160).to_owned())
}

/// [text] on one line, without the dashes, dots and [marks] around it.
pub fn bare(text: &str, marks: &str) -> String {
    let around = |letter: char| {
        letter.is_whitespace() || "-–—·•".contains(letter) || (!marks.is_empty() && marks.contains(letter))
    };
    re!(r"\s+").swap(text, " ").trim_matches(around).to_owned()
}

/// The kind of music in words; old tags hold a number, as "(17)" or "17".
fn genre(text: &str) -> Option<String> {
    let mut text = text.to_owned();
    if let Some(found) = re!(r"(?s)^[ \t\n\r\x0B\x0C]*\(?([0-9]{1,3})\)?[ \t\n\r\x0B\x0C]*(.*)$").first(&text) {
        let words = found.part(2);
        text = if words.is_empty() {
            (*GENRES.get(found.part(1).parse::<usize>().ok()?)?).to_owned()
        } else {
            words.to_owned()
        };
    }
    name(&text).map(|text| cut(&text, 60).to_owned())
}

fn lyrics(text: &str) -> Option<String> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let text = re!(r"[\x{0000}-\x{0008}\x{000B}-\x{001F}\x{007F}\x{FEFF}]+").swap(&text, "");
    let text = re!(r"\n{3,}").swap(&text, "\n\n");
    let text = trim(&text);
    (!text.is_empty()).then(|| cut(text, 60_000).to_owned())
}

fn without_sites(text: &str) -> String {
    let text = re!(concat!(r"(?i)[\(\[\{]\s*[^\)\]\}]*", site!(), r"[^\)\]\}]*[\)\]\}]")).swap(text, " ");
    let text = re!(concat!(r"(?i)(?<![\w@.-])", site!())).swap(&text, " ");
    let text = re!(r"(?i)(?<!\S)@[a-z0-9_.]{4,40}\b").swap(&text, " ");
    trim(&text).to_owned()
}

fn utf8(bytes: &[u8]) -> String {
    std::str::from_utf8(bytes).map_or_else(|_| one_byte(bytes), ToOwned::to_owned)
}

/// Text of one byte per letter. Files made in Iran often hold Windows-1256 there, whatever the tag claims; European
/// names have few letters outside ASCII, Persian ones have little else.
fn one_byte(bytes: &[u8]) -> String {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.to_owned();
    }
    if mostly_high(bytes) {
        let persian = WINDOWS_1256.decode_without_bom_handling(bytes).0;
        // That code page has only the Arabic forms of two Persian letters.
        if re!(r"\p{Arabic}").count(&persian) >= 2 {
            return persian.replace('ي', "ی").replace('ك', "ک");
        }
    }
    WINDOWS_1252.decode_without_bom_handling(bytes).0.into_owned()
}

fn mostly_high(bytes: &[u8]) -> bool {
    let high = bytes.iter().filter(|byte| !byte.is_ascii()).count();
    high >= 2 && high >= bytes.iter().filter(|byte| byte.is_ascii_alphabetic()).count()
}

/// Persian that some program once read as Western text and saved again ("ÔÈ" for "شب"): the letters are back to bytes,
/// and read properly.
fn repaired(text: String) -> String {
    const WESTERN: [(char, u8); 27] = [
        ('\u{20AC}', 0x80),
        ('\u{201A}', 0x82),
        ('\u{0192}', 0x83),
        ('\u{201E}', 0x84),
        ('\u{2026}', 0x85),
        ('\u{2020}', 0x86),
        ('\u{2021}', 0x87),
        ('\u{02C6}', 0x88),
        ('\u{2030}', 0x89),
        ('\u{0160}', 0x8A),
        ('\u{2039}', 0x8B),
        ('\u{0152}', 0x8C),
        ('\u{017D}', 0x8E),
        ('\u{2018}', 0x91),
        ('\u{2019}', 0x92),
        ('\u{201C}', 0x93),
        ('\u{201D}', 0x94),
        ('\u{2022}', 0x95),
        ('\u{2013}', 0x96),
        ('\u{2014}', 0x97),
        ('\u{02DC}', 0x98),
        ('\u{2122}', 0x99),
        ('\u{0161}', 0x9A),
        ('\u{203A}', 0x9B),
        ('\u{0153}', 0x9C),
        ('\u{017E}', 0x9E),
        ('\u{0178}', 0x9F),
    ];
    let western = |letter: char| {
        letter <= '\u{FF}'
            || ('\u{2013}'..='\u{203A}').contains(&letter)
            || WESTERN.iter().any(|(known, _)| *known == letter)
    };
    if !text.contains(|letter| ('\u{80}'..='\u{FF}').contains(&letter)) || !text.chars().all(western) {
        return text;
    }
    let bytes: Vec<u8> = text
        .chars()
        .filter_map(|letter| match u32::from(letter) {
            code @ (0..0x80 | 0xA0..=0xFF) => u8::try_from(code).ok(),
            _ => WESTERN
                .iter()
                .find(|(known, _)| *known == letter)
                .map(|(_, byte)| *byte),
        })
        .collect();
    if mostly_high(&bytes) { one_byte(&bytes) } else { text }
}

// ── MP3 ────────────────────────────────────────────────────────────────────

fn mp3(file: &mut (impl Read + Seek), size: u64) -> Option<Tags> {
    let mut found = Tags::default();
    let mut start = 0;
    // Some files carry two tags in a row; the first that names the song wins.
    for _ in 0..4 {
        let header = bytes_at(file, start, 10);
        if header.len() < 10 || &header[..3] != b"ID3" {
            break;
        }
        let Some(length) = sync_safe(&header[6..10]).map(u64::from) else {
            break;
        };
        if length > 0 && length <= MAX_INDEX && start + 10 + length <= size {
            found.fill(id3(&bytes_at(file, start + 10, length), header[3], header[5]));
        }
        start += 10 + length + if header[5] & 0x10 != 0 { 10 } else { 0 };
    }
    let (duration, bitrate) = frames(file, start, size)?;
    found.fill(id3v1(file, size));
    Some(Tags {
        format: MP3,
        duration,
        bitrate,
        ..found
    })
}

/// Seven bits a byte, so that a length can never look like the start of a frame.
fn sync_safe(bytes: &[u8]) -> Option<u32> {
    let bytes = bytes.first_chunk::<4>()?;
    bytes
        .iter()
        .all(u8::is_ascii)
        .then(|| bytes.iter().fold(0, |value, byte| value << 7 | u32::from(*byte)))
}

fn number(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(*bytes.get(at..)?.first_chunk()?))
}

fn number64(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(*bytes.get(at..)?.first_chunk()?))
}

/// Without the zero that was put after every 0xFF, so that nothing in a tag looks like sound.
fn synchronised(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        out.push(bytes[at]);
        at += if bytes[at] == 0xFF && bytes.get(at + 1) == Some(&0) {
            2
        } else {
            1
        };
    }
    out
}

fn id3(tag: &[u8], version: u8, flags: u8) -> Tags {
    let mut found = Tags::default();
    if !(2..=4).contains(&version) {
        return found;
    }
    let whole;
    let tag = if flags & 0x80 != 0 && version < 4 {
        whole = synchronised(tag);
        &whole
    } else {
        tag
    };
    let mut at = 0;
    if flags & 0x40 != 0 {
        // An extended header (in 2.2 the flag means a compression nobody defined).
        if version == 2 || tag.len() < 4 {
            return found;
        }
        at = if version == 3 {
            4 + number(tag, 0).unwrap_or(0) as usize
        } else {
            sync_safe(tag).unwrap_or(0) as usize
        };
    }
    let mut timed = None;
    let mut pictures: Vec<(u8, Vec<u8>)> = Vec::new();
    while at < tag.len() {
        let Some((id, body, next)) = id3_frame(tag, at, version) else {
            break;
        };
        at = next;
        let Some(body) = body.filter(|body| !body.is_empty()) else {
            continue;
        };
        let encoding = body[0];
        let text = |bytes: &[u8]| {
            let text = id3_text(encoding, bytes);
            (!text.is_empty()).then_some(text)
        };
        match id {
            b"TIT2" | b"TT2" => found.title = found.title.take().or_else(|| text(&body[1..])),
            b"TPE1" | b"TP1" => found.artist = found.artist.take().or_else(|| text(&body[1..])),
            b"TALB" | b"TAL" => found.album = found.album.take().or_else(|| text(&body[1..])),
            b"TCON" | b"TCO" => found.genre = found.genre.take().or_else(|| text(&body[1..])),
            b"APIC" | b"PIC" if pictures.len() < 8 => pictures.extend(id3_picture(&body, id == b"PIC")),
            b"USLT" | b"ULT" if body.len() > 4 => {
                let (_, words) = id3_pair(encoding, &body[4..]);
                found.lyrics = found.lyrics.take().or_else(|| text(words));
            }
            // Lyrics from programs that keep them in a field of their own.
            b"TXXX" | b"TXX" if body.len() > 2 => {
                let (field, words) = id3_pair(encoding, &body[1..]);
                if re!(r"(?i)^(?:uslt|(?:unsynced ?)?lyrics(?:-[a-z]{3})?)$").has(&id3_text(encoding, field)) {
                    found.lyrics = found.lyrics.take().or_else(|| text(words));
                }
            }
            b"SYLT" | b"SLT" if body.len() > 6 && body[4] == 2 => {
                timed = timed.or_else(|| id3_timed_lyrics(&body));
            }
            _ => {}
        }
    }
    if timed.is_some() {
        found.lyrics = timed;
    }
    // The front cover, or whatever picture there is.
    let front = pictures.iter().position(|(kind, _)| *kind == 3).unwrap_or(0);
    found.picture = pictures.into_iter().nth(front).map(|(_, bytes)| bytes);
    found
}

type Id3Frame<'t> = (&'t [u8], Option<Vec<u8>>, usize);

/// One frame as its name, its body when it can be read, and where the next begins; nothing at the end of the tag.
fn id3_frame(tag: &[u8], at: usize, version: u8) -> Option<Id3Frame<'_>> {
    let named = |id: &[u8]| {
        id.iter()
            .all(|letter| letter.is_ascii_uppercase() || letter.is_ascii_digit())
    };
    let end = tag.len();
    if version == 2 {
        let head = tag.get(at..at + 6)?;
        let length = u32::from_be_bytes([0, head[3], head[4], head[5]]) as usize;
        let body = tag.get(at + 6..at + 6 + length).filter(|_| named(&head[..3]))?;
        return Some((&head[..3], Some(body.to_vec()), at + 6 + length));
    }
    let head = tag.get(at..at + 10)?;
    let id = &head[..4];
    if !named(id) {
        return None;
    }
    let mut length = number(head, 4)? as usize;
    if version == 4 {
        let safe = sync_safe(&head[4..8]).map(|length| length as usize);
        // iTunes wrote plain numbers here for years: the reading that lands on another frame, or on the end of the
        // tag, is the right one.
        let lands = |length: usize| {
            at + 10 + length <= end && {
                let next = &tag[at + 10 + length..end.min(at + 14 + length)];
                next.first().is_none_or(|first| *first == 0) || (next.len() == 4 && named(next))
            }
        };
        if let Some(safe) = safe
            && (safe == length || lands(safe) || !lands(length))
        {
            length = safe;
        }
    }
    let next = at + 10 + length;
    let body = tag.get(at + 10..next)?;
    let how = head[9];
    let (sealed, skip, packed) = if version == 3 {
        let skip = if how & 0x80 != 0 { 4 } else { 0 } + usize::from(how & 0x20 != 0);
        (how & 0x40 != 0, skip, how & 0x80 != 0)
    } else {
        let skip = usize::from(how & 0x40 != 0) + if how & 0x01 != 0 { 4 } else { 0 };
        (how & 0x04 != 0, skip, how & 0x08 != 0)
    };
    if sealed {
        return Some((id, None, next));
    }
    let mut body = body.get(skip..).unwrap_or_default().to_vec();
    if version == 4 && how & 0x02 != 0 {
        body = synchronised(&body);
    }
    if packed {
        let plain = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&body, MAX_INDEX as usize);
        return Some((id, plain.ok(), next));
    }
    Some((id, Some(body), next))
}

/// The text in [bytes], encoded as the frame's first byte says.
fn id3_text(encoding: u8, bytes: &[u8]) -> String {
    let text = match encoding {
        1 => {
            let text = if let Some(rest) = bytes.strip_prefix(b"\xFE\xFF") {
                utf16(rest, u16::from_be_bytes)
            } else {
                utf16(bytes.strip_prefix(b"\xFF\xFE").unwrap_or(bytes), u16::from_le_bytes)
            };
            // Each value of a list may begin with a mark of its own.
            repaired(text.replace(['\u{FEFF}', '\u{FFFE}'], ""))
        }
        2 => repaired(utf16(bytes, u16::from_be_bytes)),
        3 => repaired(utf8(bytes)),
        _ => one_byte(bytes),
    };
    // Several values are separated by a zero: "Artist A, Artist B".
    let values: Vec<&str> = text.split('\0').map(trim).filter(|value| !value.is_empty()).collect();
    values.join(", ")
}

/// Text of two bytes per letter; a question mark for what is none.
fn utf16(bytes: &[u8], number: fn([u8; 2]) -> u16) -> String {
    let (pairs, rest) = bytes.as_chunks::<2>();
    let text = char::decode_utf16(pairs.iter().copied().map(number)).map(|letter| letter.unwrap_or('?'));
    text.chain((!rest.is_empty()).then_some('?')).collect()
}

/// [bytes] split after its first text: that text's bytes, and the rest.
fn id3_pair(encoding: u8, bytes: &[u8]) -> (&[u8], &[u8]) {
    let (at, width) = if matches!(encoding, 1 | 2) {
        let (pairs, _) = bytes.as_chunks::<2>();
        (pairs.iter().position(|pair| *pair == [0, 0]).map(|at| at * 2), 2)
    } else {
        (bytes.iter().position(|byte| *byte == 0), 1)
    };
    at.map_or((&[], bytes), |at| (&bytes[..at], &bytes[at + width..]))
}

/// The kind of picture and its bytes.
fn id3_picture(body: &[u8], old: bool) -> Option<(u8, Vec<u8>)> {
    let rest = if old {
        body.get(4..).filter(|_| body.len() >= 6)?
    } else {
        let at = 1 + body.get(1..)?.iter().position(|byte| *byte == 0)?;
        // A link, not a picture.
        if at > 64 || &body[1..at] == b"-->" {
            return None;
        }
        &body[at + 1..]
    };
    if rest.len() < 3 {
        return None;
    }
    let (_, bytes) = id3_pair(body[0], &rest[1..]);
    // Some programs write the description's end in the wrong width.
    let zeros = bytes.iter().take_while(|byte| **byte == 0).count();
    [bytes, &bytes[zeros..], &rest[2..]]
        .into_iter()
        .find(|bytes| is_picture(bytes))
        .map(|bytes| (rest[0], bytes.to_vec()))
}

fn is_picture(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\xFF\xD8\xFF")
        || bytes.starts_with(b"\x89PNG")
        || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"))
}

/// Lyrics with times, as LRC lines.
fn id3_timed_lyrics(body: &[u8]) -> Option<String> {
    let encoding = body[0];
    let (_, mut rest) = id3_pair(encoding, &body[6..]);
    let mut lines = Vec::new();
    while rest.len() > 4 && lines.len() < 2000 {
        let (text, after) = id3_pair(encoding, rest);
        if after.len() < 4 || after.len() == rest.len() {
            break;
        }
        lines.push((number(after, 0)?, id3_text(encoding, text)));
        rest = &after[4..];
    }
    if lines.len() < 2 {
        return None;
    }
    lines.sort_by_key(|(at, _)| *at);
    let lines: Vec<String> = lines
        .into_iter()
        .map(|(at, text)| format!("[{:02}:{:02}.{:02}]{text}", at / 60_000, at / 1000 % 60, at % 1000 / 10))
        .collect();
    Some(lines.join("\n"))
}

fn id3v1(file: &mut (impl Read + Seek), size: u64) -> Tags {
    let mut found = Tags::default();
    let Some(from) = size.checked_sub(128) else {
        return found;
    };
    let tag = bytes_at(file, from, 128);
    if tag.len() < 128 || &tag[..3] != b"TAG" {
        return found;
    }
    let text = |at: usize| {
        let bytes = tag[at..at + 30].split(|byte| *byte == 0).next().unwrap_or_default();
        let text = one_byte(bytes);
        let text = trim(&text);
        (!text.is_empty()).then(|| text.to_owned())
    };
    found.title = text(3);
    found.artist = text(33);
    found.album = text(63);
    // 0 ("Blues") is also what programs write that know no kind.
    let kind = usize::from(tag[127]);
    found.genre = GENRES.get(kind).filter(|_| kind > 0).map(|genre| (*genre).to_owned());
    found
}

/// The headers of a file's frames, read a good piece at a time.
struct Sound<'f, F> {
    file: &'f mut F,
    buffer: Vec<u8>,
    /// Where in the file the buffer begins.
    from: u64,
}

impl<F: Read + Seek> Sound<'_, F> {
    fn frame(&mut self, at: u64) -> Option<Frame> {
        if at < self.from || at + 4 > self.from + self.buffer.len() as u64 {
            self.buffer = bytes_at(self.file, at, 262_144);
            self.from = at;
        }
        let at = usize::try_from(at - self.from).ok()?;
        Frame::read(self.buffer.get(at..)?.first_chunk()?)
    }
}

/// A Layer III frame header.
#[derive(Clone, Copy)]
struct Frame {
    length: u64,
    samples: u32,
    rate: u32,
}

impl Frame {
    fn read(bytes: &[u8; 4]) -> Option<Self> {
        let [first, b, c, _] = *bytes;
        if first != 0xFF || b & 0xE0 != 0xE0 || (b >> 1) & 3 != 1 {
            return None;
        }
        let version = (b >> 3) & 3;
        let rate = match (version, (c >> 2) & 3) {
            (3, 0) => 44_100,
            (3, 1) => 48_000,
            (3, 2) => 32_000,
            (2, 0) => 22_050,
            (2, 1) => 24_000,
            (2, 2) => 16_000,
            (0, 0) => 11_025,
            (0, 1) => 12_000,
            (0, 2) => 8_000,
            _ => return None,
        };
        let (rates, samples) = if version == 3 {
            (BITRATES_V1, 1152)
        } else {
            (BITRATES_V2, 576)
        };
        let kbps = rates.get(usize::from(c >> 4)).copied().filter(|kbps| *kbps > 0)?;
        Some(Self {
            length: u64::from(samples / 8 * kbps * 1000 / rate + u32::from((c >> 1) & 1)),
            samples,
            rate,
        })
    }
}

/// How long the sound lasts and its bitrate, by walking its frames from [start] to the end. A header that states the
/// length is not believed: a file that lost its end would show a length nobody can reach.
fn frames(file: &mut (impl Read + Seek), start: u64, size: u64) -> Option<(i64, i64)> {
    let mut sound = Sound {
        file,
        buffer: Vec::new(),
        from: 0,
    };
    let mut at = start;
    let (mut count, mut bytes, mut time, mut missed) = (0_u64, 0_u64, 0.0_f64, 0_u32);
    while at + 4 <= size {
        let mut frame = sound.frame(at);
        // The first frame counts only when others follow it: any two bytes can look like the start of one.
        if count == 0
            && let Some(one) = frame
        {
            let second = sound.frame(at + one.length).filter(|two| two.rate == one.rate);
            let third = second.and_then(|two| sound.frame(at + one.length + two.length));
            frame = third.filter(|three| three.rate == one.rate).map(|_| one);
        }
        let Some(frame) = frame else {
            at += 1;
            missed += 1;
            // Junk between the tag and the sound, or in the middle of it.
            if missed > if count == 0 { 1_048_576 } else { 131_072 } {
                break;
            }
            continue;
        };
        missed = 0;
        count += 1;
        bytes += frame.length;
        time += f64::from(frame.samples) / f64::from(frame.rate);
        at += frame.length;
    }
    (count >= 10 && time > 0.0).then(|| {
        (
            (time * 1000.0).round() as i64,
            (bytes as f64 * 8.0 / time / 1000.0).round() as i64,
        )
    })
}

// ── M4A ────────────────────────────────────────────────────────────────────

fn m4a(file: &mut (impl Read + Seek), size: u64) -> Option<Tags> {
    let mut at = 0;
    let mut moov: Option<Vec<u8>> = None;
    let mut bytes = 0;
    let mut pieces = Vec::new();
    for _ in 0..100_000 {
        if at + 8 > size {
            break;
        }
        let head = bytes_at(file, at, 16);
        let Some((length, skip)) = atom_size(&head, size - at).filter(|(length, skip)| length >= skip) else {
            break;
        };
        let kind = &head[4..8];
        if kind == b"mdat" {
            bytes += length.min(size - at) - skip;
        }
        if (kind == b"moov" && moov.is_none()) || kind == b"moof" {
            if length > MAX_INDEX || at + length > size {
                break;
            }
            let body = bytes_at(file, at + skip, length - skip);
            if kind == b"moov" {
                moov = Some(body);
            } else {
                pieces.push(body);
            }
        }
        at = at.saturating_add(length);
    }
    let moov = moov?;

    let mut duration = 0;
    let mut sound = false;
    for (kind, body) in atoms(&moov) {
        if kind != b"trak" {
            continue;
        }
        let media = atom(body, b"mdia").unwrap_or_default();
        if atom(media, b"hdlr").and_then(|body| body.get(8..12)) != Some(b"soun") {
            continue;
        }
        let kinds = atom(media, b"minf")
            .and_then(|body| atom(body, b"stbl"))
            .and_then(|body| atom(body, b"stsd"));
        // Apple Lossless and the protected songs of the old store play on few phones; AAC plays on all of them.
        if kinds.and_then(|body| body.get(12..16)) != Some(b"mp4a") {
            continue;
        }
        sound = true;
        let clock = atom(media, b"mdhd").unwrap_or_default();
        duration = duration.max(atom_time(clock));
        // A file made of fragments, as videos are split for the web, says zero up front: its length is that of the
        // fragments together.
        if duration == 0 && !pieces.is_empty() {
            duration = pieces_time(&pieces, &moov, atom(body, b"tkhd").unwrap_or_default(), clock);
        }
    }
    if !sound {
        return None;
    }
    if duration <= 0 {
        duration = atom_time(atom(&moov, b"mvhd").unwrap_or_default());
    }

    let mut found = Tags {
        format: M4A,
        duration,
        bitrate: if duration > 0 {
            (bytes as f64 * 8.0 / duration as f64).round() as i64
        } else {
            0
        },
        ..Tags::default()
    };
    let meta = atom(&moov, b"udta").and_then(|body| atom(body, b"meta"));
    // "meta" has four bytes of its own before its atoms; QuickTime's has not.
    let list = meta.and_then(|meta| {
        meta.get(4..)
            .and_then(|meta| atom(meta, b"ilst"))
            .or_else(|| atom(meta, b"ilst"))
    });
    let mut band = None;
    for (kind, body) in atoms(list.unwrap_or_default()) {
        for (inner, data) in atoms(body) {
            let Some(value) = data.get(8..).filter(|value| inner == b"data" && !value.is_empty()) else {
                continue;
            };
            let text = || {
                let text = repaired(utf8(value));
                let text = trim(&text);
                (!text.is_empty()).then(|| text.to_owned())
            };
            match kind {
                b"covr" if found.picture.is_none() && is_picture(value) => found.picture = Some(value.to_vec()),
                b"\xA9nam" => found.title = found.title.take().or_else(text),
                b"\xA9ART" => found.artist = found.artist.take().or_else(text),
                b"\xA9alb" => found.album = found.album.take().or_else(text),
                b"\xA9lyr" => found.lyrics = found.lyrics.take().or_else(text),
                b"\xA9gen" => found.genre = found.genre.take().or_else(text),
                b"aART" => band = band.take().or_else(text),
                _ => {}
            }
        }
    }
    found.artist = found.artist.take().or(band);
    Some(found)
}

/// An atom's whole length and the length of its header.
fn atom_size(head: &[u8], left: u64) -> Option<(u64, u64)> {
    if head.len() < 8 {
        return None;
    }
    match number(head, 0)? {
        0 => Some((left, 8)),
        1 => number64(head, 8).map(|length| (length, 16)),
        length => Some((u64::from(length), 8)),
    }
}

/// The atoms inside [bytes], as their names and bodies.
fn atoms(bytes: &[u8]) -> Vec<(&[u8], &[u8])> {
    let mut found = Vec::new();
    let mut rest = bytes;
    while let Some((length, skip)) = atom_size(rest, rest.len() as u64) {
        let (Ok(length), Ok(skip)) = (usize::try_from(length), usize::try_from(skip)) else {
            break;
        };
        if length < skip || length > rest.len() {
            break;
        }
        found.push((&rest[4..8], &rest[skip..length]));
        rest = &rest[length..];
    }
    found
}

fn atom<'b>(bytes: &'b [u8], name: &[u8]) -> Option<&'b [u8]> {
    atoms(bytes)
        .into_iter()
        .find(|(kind, _)| *kind == name)
        .map(|(_, body)| body)
}

/// The length of a track's fragments ("moof" atoms) together, in milliseconds.
fn pieces_time(pieces: &[Vec<u8>], moov: &[u8], tkhd: &[u8], mdhd: &[u8]) -> i64 {
    let field = |body: &[u8]| {
        (body.len() >= 24)
            .then(|| number(body, if body[0] == 1 { 20 } else { 12 }))
            .flatten()
    };
    let (Some(track), Some(scale)) = (field(tkhd), field(mdhd).filter(|scale| *scale > 0)) else {
        return 0;
    };
    let usual = atoms(atom(moov, b"mvex").unwrap_or_default())
        .into_iter()
        .filter(|(kind, body)| *kind == b"trex" && number(body, 4) == Some(track))
        .filter_map(|(_, body)| number(body, 12))
        .next_back()
        .unwrap_or(0);
    let mut total = 0_u64;
    for (kind, traf) in pieces.iter().flat_map(|piece| atoms(piece)) {
        let head = atom(traf, b"tfhd").filter(|_| kind == b"traf").unwrap_or_default();
        if number(head, 4) != Some(track) {
            continue;
        }
        let flags = number(head, 0).unwrap_or(0) & 0xFF_FFFF;
        let at = 8 + if flags & 1 != 0 { 8 } else { 0 } + if flags & 2 != 0 { 4 } else { 0 };
        let each = number(head, at).filter(|_| flags & 8 != 0).unwrap_or(usual);
        for (kind, run) in atoms(traf) {
            let (b"trun", Some(flags), Some(count)) = (kind, number(run, 0), number(run, 4)) else {
                continue;
            };
            if flags & 0x100 == 0 {
                total = total.saturating_add(u64::from(count) * u64::from(each));
                continue;
            }
            let first = 8 + if flags & 1 != 0 { 4 } else { 0 } + if flags & 4 != 0 { 4 } else { 0 };
            let step = 4 * (1 + (flags & 0xE00).count_ones() as usize);
            total += (first..)
                .step_by(step)
                .take(count as usize)
                .map_while(|at| number(run, at))
                .map(u64::from)
                .sum::<u64>();
        }
    }
    milliseconds(total, scale)
}

/// The length in a "mdhd" or "mvhd" atom, in milliseconds.
fn atom_time(body: &[u8]) -> i64 {
    let long = body.first() == Some(&1);
    let (scale, length) = if long {
        (number(body, 20), number64(body, 24))
    } else {
        (number(body, 12), number(body, 16).map(u64::from))
    };
    match (scale, length) {
        (Some(scale), Some(length)) if scale > 0 && length != 0xFFFF_FFFF => milliseconds(length, scale),
        _ => 0,
    }
}

fn milliseconds(length: u64, scale: u32) -> i64 {
    let time = length as f64 / f64::from(scale) * 1000.0;
    if time < 86_400_000.0 { time.round() as i64 } else { 0 }
}
