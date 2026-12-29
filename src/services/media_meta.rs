use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

// ── Audio Metadata Parser (ID3v2.2–2.4, ID3v1, MP3 Frame, M4A Atoms) ───────

#[derive(Debug, Clone, Default)]
pub struct AudioMetadata {
    pub format: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub lyrics: Option<String>,
    pub duration: i32,
    pub bitrate: i32,
    pub has_cover: bool,
}

const ID3V1_GENRES: &[&str] = &[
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
];

const BITRATES_V1_L3: [i32; 16] = [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0];
const BITRATES_V2_L3: [i32; 16] = [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160, 0];

pub fn clean_tag_text(raw: &str) -> Option<String> {
    let mut cleaned = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_control()
            || matches!(
                ch,
                '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}'
            )
        {
            cleaned.push(' ');
        } else {
            cleaned.push(ch);
        }
    }
    let stripped = strip_site_watermarks(&cleaned);
    let trimmed = stripped.trim_matches(|c: char| c.is_whitespace() || matches!(c, '|' | '~' | '_' | '-'));
    let lower = trimmed.to_ascii_lowercase();
    if trimmed.is_empty()
        || matches!(
            lower.as_str(),
            "unknown" | "unknown artist" | "unknown album" | "untitled" | "various artists"
        )
    {
        return None;
    }
    Some(trimmed.chars().take(160).collect())
}

fn strip_site_watermarks(text: &str) -> String {
    let mut out = Vec::new();
    for word in text.split_whitespace() {
        let lower = word
            .trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | '{' | '}' | ',' | '.'))
            .to_ascii_lowercase();
        let is_domain = (lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("www.")
            || lower.ends_with(".ir")
            || lower.ends_with(".com")
            || lower.ends_with(".net")
            || lower.ends_with(".org")
            || lower.ends_with(".music")
            || lower.ends_with(".me"))
            && lower.contains('.');
        if !is_domain {
            out.push(word);
        }
    }
    out.join(" ")
}

/// Extract clean `(title, artist)` from a song filename like `"01. Artist - Song (site.ir) 320.mp3"`.
pub fn parse_audio_filename(filename: &str) -> (Option<String>, Option<String>) {
    let base = filename.rsplit(['/', '\\']).next().unwrap_or(filename);
    let without_ext = base
        .rsplit_once('.')
        .map(|(stem, ext)| {
            if matches!(
                ext.to_ascii_lowercase().as_str(),
                "mp3" | "m4a" | "aac" | "mp4" | "flac" | "ogg"
            ) {
                stem
            } else {
                base
            }
        })
        .unwrap_or(base);
    let mut name = without_ext.replace(['_', '+'], " ");
    for br in ["320kbps", "256kbps", "192kbps", "128kbps", "320", "128"] {
        if let Some(pos) = name.to_ascii_lowercase().rfind(br)
            && pos + br.len() >= name.len().saturating_sub(2)
        {
            name.truncate(pos);
        }
    }
    let trimmed = name
        .trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, '.' | ')' | '-' | ' '))
        .trim();
    let normalized = if !trimmed.contains(' ') && trimmed.contains('-') {
        trimmed.replace('-', " ")
    } else {
        trimmed.to_owned()
    };
    for sep in [" - ", " – ", " — "] {
        if let Some((a, t)) = normalized.split_once(sep) {
            let artist = clean_tag_text(a);
            let title = clean_tag_text(t);
            if artist.is_some() && title.is_some() {
                return (title, artist);
            }
        }
    }
    (clean_tag_text(&normalized), None)
}

fn decode_id3_string(encoding: u8, bytes: &[u8]) -> String {
    match encoding {
        0 => bytes.iter().take_while(|&&b| b != 0).map(|&b| b as char).collect(),
        1 | 2 => {
            let (le, slice) = if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
                (true, &bytes[2..])
            } else if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
                (false, &bytes[2..])
            } else {
                (false, bytes)
            };
            let mut units = Vec::with_capacity(slice.len() / 2);
            for &chunk in slice.as_chunks::<2>().0 {
                let u = if le {
                    u16::from_le_bytes(chunk)
                } else {
                    u16::from_be_bytes(chunk)
                };
                if u == 0 {
                    break;
                }
                units.push(u);
            }
            String::from_utf16_lossy(&units)
        }
        _ => {
            let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
            String::from_utf8_lossy(&bytes[..end]).into_owned()
        }
    }
}

fn synchsafe_u32(b: &[u8]) -> usize {
    if b.len() < 4 {
        return 0;
    }
    (((b[0] & 0x7F) as usize) << 21)
        | (((b[1] & 0x7F) as usize) << 14)
        | (((b[2] & 0x7F) as usize) << 7)
        | ((b[3] & 0x7F) as usize)
}

pub fn parse_audio_bytes(data: &[u8], fallback_name: &str) -> AudioMetadata {
    let mut meta = AudioMetadata::default();
    if data.len() >= 12 && &data[4..8] == b"ftyp" {
        meta.format = "m4a".into();
        parse_m4a(data, &mut meta);
    } else {
        meta.format = "mp3".into();
        parse_mp3(data, &mut meta);
    }
    if meta.title.is_none() || meta.artist.is_none() {
        let (f_title, f_artist) = parse_audio_filename(fallback_name);
        if meta.title.is_none() {
            meta.title = f_title;
        }
        if meta.artist.is_none() {
            meta.artist = f_artist;
        }
    }
    meta
}

fn parse_mp3(data: &[u8], meta: &mut AudioMetadata) {
    let mut audio_start = 0usize;
    if data.len() >= 10 && &data[0..3] == b"ID3" {
        let ver = data[3];
        let tag_size = synchsafe_u32(&data[6..10]);
        let end = (10 + tag_size).min(data.len());
        audio_start = end;
        let mut pos = 10usize;
        if (data[5] & 0x40) != 0 && pos + 4 <= end {
            let ext = if ver == 4 {
                synchsafe_u32(&data[pos..pos + 4])
            } else {
                u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as usize
            };
            pos = pos.saturating_add(ext).min(end);
        }
        while pos < end {
            if ver == 2 {
                if pos + 6 > end || data[pos] == 0 {
                    break;
                }
                let id = &data[pos..pos + 3];
                let sz = ((data[pos + 3] as usize) << 16) | ((data[pos + 4] as usize) << 8) | (data[pos + 5] as usize);
                pos += 6;
                if sz == 0 || pos + sz > end {
                    break;
                }
                let payload = &data[pos..pos + sz];
                pos += sz;
                apply_id3_frame(id, payload, meta);
            } else {
                if pos + 10 > end || data[pos] == 0 {
                    break;
                }
                let id = &data[pos..pos + 4];
                let sz = if ver == 4 {
                    synchsafe_u32(&data[pos + 4..pos + 8])
                } else {
                    u32::from_be_bytes([data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]]) as usize
                };
                pos += 10;
                if sz == 0 || pos + sz > end {
                    break;
                }
                let payload = &data[pos..pos + sz];
                pos += sz;
                apply_id3_frame(id, payload, meta);
            }
        }
    }

    // ID3v1 fallback at EOF
    if data.len() >= 128 && &data[data.len() - 128..data.len() - 125] == b"TAG" {
        let tail = &data[data.len() - 128..];
        if meta.title.is_none() {
            meta.title = clean_tag_text(&decode_id3_string(0, &tail[3..33]));
        }
        if meta.artist.is_none() {
            meta.artist = clean_tag_text(&decode_id3_string(0, &tail[33..63]));
        }
        if meta.album.is_none() {
            meta.album = clean_tag_text(&decode_id3_string(0, &tail[63..93]));
        }
        if meta.genre.is_none()
            && let Some(&g) = ID3V1_GENRES.get(tail[127] as usize)
        {
            meta.genre = Some(g.to_owned());
        }
    }

    // Scan first valid MPEG sync header for bitrate and duration estimation
    let scan_end = (audio_start + 8192).min(data.len().saturating_sub(4));
    let mut i = audio_start;
    while i < scan_end {
        if data[i] == 0xFF && (data[i + 1] & 0xE0) == 0xE0 {
            let ver_bits = (data[i + 1] >> 3) & 0x03;
            let layer_bits = (data[i + 1] >> 1) & 0x03;
            let br_idx = ((data[i + 2] >> 4) & 0x0F) as usize;
            let sr_idx = ((data[i + 2] >> 2) & 0x03) as usize;
            if ver_bits != 1 && layer_bits == 1 && br_idx > 0 && br_idx < 15 && sr_idx < 3 {
                let kbps = if ver_bits == 3 {
                    BITRATES_V1_L3[br_idx]
                } else {
                    BITRATES_V2_L3[br_idx]
                };
                if kbps > 0 {
                    meta.bitrate = kbps;
                    let audio_bytes = data.len().saturating_sub(audio_start) as i64;
                    meta.duration = ((audio_bytes * 8) / (i64::from(kbps) * 1000)) as i32;
                    break;
                }
            }
        }
        i += 1;
    }
}

fn apply_id3_frame(id: &[u8], payload: &[u8], meta: &mut AudioMetadata) {
    if payload.is_empty() {
        return;
    }
    match id {
        b"TIT2" | b"TT2" => {
            if meta.title.is_none() {
                meta.title = clean_tag_text(&decode_id3_string(payload[0], &payload[1..]));
            }
        }
        b"TPE1" | b"TP1" => {
            if meta.artist.is_none() {
                meta.artist = clean_tag_text(&decode_id3_string(payload[0], &payload[1..]));
            }
        }
        b"TALB" | b"TAL" => {
            if meta.album.is_none() {
                meta.album = clean_tag_text(&decode_id3_string(payload[0], &payload[1..]));
            }
        }
        b"TCON" | b"TCO" => {
            if meta.genre.is_none() {
                let raw = decode_id3_string(payload[0], &payload[1..]);
                let trimmed = raw.trim();
                if let Some(num_str) = trimmed.strip_prefix('(').and_then(|s| s.split(')').next())
                    && let Ok(idx) = num_str.parse::<usize>()
                    && let Some(&g) = ID3V1_GENRES.get(idx)
                {
                    meta.genre = Some(g.to_owned());
                } else {
                    meta.genre = clean_tag_text(trimmed);
                }
            }
        }
        b"USLT" | b"ULT" if payload.len() > 4 => {
            let enc = payload[0];
            let rest = &payload[4..];
            let body = if enc == 1 || enc == 2 {
                let mut skip = 0usize;
                while skip + 1 < rest.len() {
                    if rest[skip] == 0 && rest[skip + 1] == 0 {
                        skip += 2;
                        break;
                    }
                    skip += 2;
                }
                decode_id3_string(enc, &rest[skip.min(rest.len())..])
            } else {
                let skip = rest.iter().position(|&b| b == 0).map(|p| p + 1).unwrap_or(0);
                decode_id3_string(enc, &rest[skip.min(rest.len())..])
            };
            let trimmed = body.trim();
            if !trimmed.is_empty() && meta.lyrics.is_none() {
                meta.lyrics = Some(trimmed.chars().take(16_000).collect());
            }
        }
        b"APIC" | b"PIC" => {
            meta.has_cover = true;
        }
        _ => {}
    }
}

fn parse_m4a(data: &[u8], meta: &mut AudioMetadata) {
    walk_mp4_atoms(data, 0, data.len(), 0, meta);
}

fn walk_mp4_atoms(data: &[u8], start: usize, end: usize, depth: usize, meta: &mut AudioMetadata) {
    if depth > 8 {
        return;
    }
    let mut pos = start;
    while pos + 8 <= end {
        let sz = u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as usize;
        let kind = &data[pos + 4..pos + 8];
        let atom_end = if sz == 0 {
            end
        } else if sz < 8 || pos + sz > end {
            break;
        } else {
            pos + sz
        };
        let body_start = pos + 8;
        match kind {
            b"moov" | b"udta" | b"ilst" => walk_mp4_atoms(data, body_start, atom_end, depth + 1, meta),
            b"meta" if body_start + 4 <= atom_end => walk_mp4_atoms(data, body_start + 4, atom_end, depth + 1, meta),
            b"mvhd" if body_start + 20 <= atom_end => {
                let version = data[body_start];
                if version == 0 && body_start + 20 <= atom_end {
                    let timescale = u32::from_be_bytes([
                        data[body_start + 12],
                        data[body_start + 13],
                        data[body_start + 14],
                        data[body_start + 15],
                    ]);
                    let dur = u32::from_be_bytes([
                        data[body_start + 16],
                        data[body_start + 17],
                        data[body_start + 18],
                        data[body_start + 19],
                    ]);
                    if let Some(secs) = dur.checked_div(timescale) {
                        meta.duration = secs as i32;
                    }
                }
            }
            b"\xA9nam" | b"\xA9ART" | b"\xA9alb" | b"\xA9gen" | b"\xA9lyr" | b"covr" => {
                if kind == b"covr" {
                    meta.has_cover = true;
                } else if let Some(val) = extract_mp4_data_text(&data[body_start..atom_end]) {
                    match kind {
                        b"\xA9nam" => meta.title = clean_tag_text(&val),
                        b"\xA9ART" => meta.artist = clean_tag_text(&val),
                        b"\xA9alb" => meta.album = clean_tag_text(&val),
                        b"\xA9gen" => meta.genre = clean_tag_text(&val),
                        b"\xA9lyr" => {
                            let t = val.trim();
                            if !t.is_empty() {
                                meta.lyrics = Some(t.chars().take(16_000).collect());
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        pos = atom_end;
    }
}

fn extract_mp4_data_text(slice: &[u8]) -> Option<String> {
    let mut pos = 0usize;
    while pos + 8 <= slice.len() {
        let sz = u32::from_be_bytes([slice[pos], slice[pos + 1], slice[pos + 2], slice[pos + 3]]) as usize;
        if sz < 16 || pos + sz > slice.len() {
            break;
        }
        if &slice[pos + 4..pos + 8] == b"data" {
            return Some(String::from_utf8_lossy(&slice[pos + 16..pos + sz]).into_owned());
        }
        pos += sz;
    }
    None
}

// ── Binary Installer Parser (Android APK/ZIP/AXML, Windows PE/EXE, MSI) ───

#[derive(Debug, Clone)]
pub struct PackageMetadata {
    pub kind: String,
    pub package_id: Option<String>,
    pub name: Option<String>,
    pub version: Option<String>,
    pub version_code: i64,
    pub min_sdk: i64,
    pub signer_sha256: Option<String>,
    pub abis: Vec<String>,
}

impl PackageMetadata {
    pub fn to_json(&self) -> Value {
        json!({
            "type": self.kind,
            "id": self.package_id,
            "name": self.name,
            "version": self.version,
            "build": self.version_code,
            "needs": self.min_sdk,
            "signer": self.signer_sha256,
            "runs": self.abis,
        })
    }
}

pub fn parse_package_bytes(data: &[u8]) -> Option<PackageMetadata> {
    if data.len() < 8 {
        return None;
    }
    if &data[0..4] == b"PK\x03\x04" {
        return parse_apk_zip(data);
    }
    if &data[0..2] == b"MZ" {
        let mut abis = Vec::new();
        if data.len() >= 64 {
            let pe_off = u32::from_le_bytes([data[60], data[61], data[62], data[63]]) as usize;
            if pe_off + 6 <= data.len() && &data[pe_off..pe_off + 4] == b"PE\0\0" {
                let machine = u16::from_le_bytes([data[pe_off + 4], data[pe_off + 5]]);
                match machine {
                    0x8664 => abis.push("x86_64".into()),
                    0x014C => abis.push("x86".into()),
                    0xAA64 => abis.push("arm64".into()),
                    _ => {}
                }
            }
        }
        return Some(PackageMetadata {
            kind: "exe".into(),
            package_id: None,
            name: None,
            version: None,
            version_code: 0,
            min_sdk: 0,
            signer_sha256: None,
            abis,
        });
    }
    if &data[0..8] == b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1" {
        return Some(PackageMetadata {
            kind: "msi".into(),
            package_id: None,
            name: None,
            version: None,
            version_code: 0,
            min_sdk: 0,
            signer_sha256: None,
            abis: Vec::new(),
        });
    }
    None
}

fn parse_apk_zip(data: &[u8]) -> Option<PackageMetadata> {
    // Locate ZIP End of Central Directory (EOCD)
    let min_pos = data.len().saturating_sub(65_557);
    let mut eocd = None;
    for i in (min_pos..=data.len().saturating_sub(22)).rev() {
        if &data[i..i + 4] == b"PK\x05\x06" {
            eocd = Some(i);
            break;
        }
    }
    let eocd_pos = eocd?;
    let cd_size = u32::from_le_bytes([
        data[eocd_pos + 12],
        data[eocd_pos + 13],
        data[eocd_pos + 14],
        data[eocd_pos + 15],
    ]) as usize;
    let cd_off = u32::from_le_bytes([
        data[eocd_pos + 16],
        data[eocd_pos + 17],
        data[eocd_pos + 18],
        data[eocd_pos + 19],
    ]) as usize;
    if cd_off + cd_size > data.len() {
        return None;
    }

    let mut manifest_bytes: Option<Vec<u8>> = None;
    let mut cert_bytes: Option<Vec<u8>> = None;
    let mut abis: BTreeSet<String> = BTreeSet::new();

    let mut pos = cd_off;
    let cd_end = cd_off + cd_size;
    while pos + 46 <= cd_end && &data[pos..pos + 4] == b"PK\x01\x02" {
        let method = u16::from_le_bytes([data[pos + 10], data[pos + 11]]);
        let comp_sz = u32::from_le_bytes([data[pos + 20], data[pos + 21], data[pos + 22], data[pos + 23]]) as usize;
        let uncomp_sz = u32::from_le_bytes([data[pos + 24], data[pos + 25], data[pos + 26], data[pos + 27]]) as usize;
        let name_len = u16::from_le_bytes([data[pos + 28], data[pos + 29]]) as usize;
        let extra_len = u16::from_le_bytes([data[pos + 30], data[pos + 31]]) as usize;
        let comment_len = u16::from_le_bytes([data[pos + 32], data[pos + 33]]) as usize;
        let lfh_off = u32::from_le_bytes([data[pos + 42], data[pos + 43], data[pos + 44], data[pos + 45]]) as usize;
        if pos + 46 + name_len > cd_end {
            break;
        }
        let name = String::from_utf8_lossy(&data[pos + 46..pos + 46 + name_len]).into_owned();
        pos += 46 + name_len + extra_len + comment_len;

        if let Some(rest) = name.strip_prefix("lib/")
            && let Some((abi, file)) = rest.split_once('/')
            && file.ends_with(".so")
            && !abi.is_empty()
        {
            abis.insert(abi.to_owned());
        }
        let want_manifest = name == "AndroidManifest.xml" && uncomp_sz <= 4 * 1024 * 1024;
        let want_cert = cert_bytes.is_none()
            && name.starts_with("META-INF/")
            && (name.ends_with(".RSA") || name.ends_with(".DSA") || name.ends_with(".EC"))
            && uncomp_sz <= 512 * 1024;

        if (want_manifest || want_cert) && lfh_off + 30 <= data.len() && &data[lfh_off..lfh_off + 4] == b"PK\x03\x04" {
            let l_name = u16::from_le_bytes([data[lfh_off + 26], data[lfh_off + 27]]) as usize;
            let l_extra = u16::from_le_bytes([data[lfh_off + 28], data[lfh_off + 29]]) as usize;
            let d_start = lfh_off + 30 + l_name + l_extra;
            if d_start + comp_sz <= data.len() {
                let raw = &data[d_start..d_start + comp_sz];
                let decoded = match method {
                    0 => Some(raw.to_vec()),
                    8 => inflate_raw(raw, uncomp_sz.max(comp_sz * 4).min(4 * 1024 * 1024)),
                    _ => None,
                };
                if let Some(buf) = decoded {
                    if want_manifest {
                        manifest_bytes = Some(buf);
                    } else if want_cert {
                        cert_bytes = Some(buf);
                    }
                }
            }
        }
    }

    let manifest = manifest_bytes?;
    let axml = parse_android_axml(&manifest)?;
    let pkg = axml.package_id?;
    if axml.is_split || !pkg.contains('.') {
        return None;
    }
    let signer_sha256 = cert_bytes.map(|b| {
        Sha256::digest(&b)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    });

    Some(PackageMetadata {
        kind: "apk".into(),
        package_id: Some(pkg),
        name: axml.label,
        version: axml.version_name,
        version_code: axml.version_code,
        min_sdk: axml.min_sdk,
        signer_sha256,
        abis: abis.into_iter().collect(),
    })
}

#[derive(Default)]
struct AxmlInfo {
    package_id: Option<String>,
    version_name: Option<String>,
    version_code: i64,
    min_sdk: i64,
    label: Option<String>,
    is_split: bool,
}

fn parse_android_axml(data: &[u8]) -> Option<AxmlInfo> {
    if data.len() < 8 {
        return None;
    }
    let chunk_type = u16::from_le_bytes([data[0], data[1]]);
    if chunk_type != 0x0003 {
        return None;
    }
    let mut strings: Vec<String> = Vec::new();
    let mut res_ids: Vec<u32> = Vec::new();
    let mut info = AxmlInfo::default();

    let mut pos = u16::from_le_bytes([data[2], data[3]]) as usize;
    while pos + 8 <= data.len() {
        let ctype = u16::from_le_bytes([data[pos], data[pos + 1]]);
        let hdr_sz = u16::from_le_bytes([data[pos + 2], data[pos + 3]]) as usize;
        let csize = u32::from_le_bytes([data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]]) as usize;
        if csize < 8 || pos + csize > data.len() {
            break;
        }
        let chunk = &data[pos..pos + csize];
        match ctype {
            0x0001 if chunk.len() >= 28 => {
                // StringPool
                let count = u32::from_le_bytes([chunk[8], chunk[9], chunk[10], chunk[11]]) as usize;
                let flags = u32::from_le_bytes([chunk[16], chunk[17], chunk[18], chunk[19]]);
                let strings_start = u32::from_le_bytes([chunk[20], chunk[21], chunk[22], chunk[23]]) as usize;
                let utf8 = (flags & 0x100) != 0;
                strings.reserve(count.min(16_384));
                for idx in 0..count.min(16_384) {
                    let off_pos = hdr_sz + idx * 4;
                    if off_pos + 4 > chunk.len() {
                        break;
                    }
                    let rel = u32::from_le_bytes([
                        chunk[off_pos],
                        chunk[off_pos + 1],
                        chunk[off_pos + 2],
                        chunk[off_pos + 3],
                    ]) as usize;
                    let s_pos = strings_start + rel;
                    if s_pos >= chunk.len() {
                        strings.push(String::new());
                        continue;
                    }
                    if utf8 {
                        let mut p = s_pos;
                        if (chunk[p] & 0x80) != 0 {
                            p += 2;
                        } else {
                            p += 1;
                        }
                        if p >= chunk.len() {
                            strings.push(String::new());
                            continue;
                        }
                        let blen = if (chunk[p] & 0x80) != 0 && p + 1 < chunk.len() {
                            let l = (((chunk[p] & 0x7F) as usize) << 8) | (chunk[p + 1] as usize);
                            p += 2;
                            l
                        } else {
                            let l = chunk[p] as usize;
                            p += 1;
                            l
                        };
                        let s_end = (p + blen).min(chunk.len());
                        strings.push(String::from_utf8_lossy(&chunk[p..s_end]).into_owned());
                    } else if s_pos + 2 <= chunk.len() {
                        let mut p = s_pos;
                        let first = u16::from_le_bytes([chunk[p], chunk[p + 1]]) as usize;
                        p += 2;
                        let chars = if (first & 0x8000) != 0 && p + 2 <= chunk.len() {
                            let second = u16::from_le_bytes([chunk[p], chunk[p + 1]]) as usize;
                            p += 2;
                            ((first & 0x7FFF) << 16) | second
                        } else {
                            first
                        };
                        let byte_end = (p + chars * 2).min(chunk.len());
                        let units: Vec<u16> = chunk[p..byte_end]
                            .as_chunks::<2>()
                            .0
                            .iter()
                            .copied()
                            .map(u16::from_le_bytes)
                            .collect();
                        strings.push(String::from_utf16_lossy(&units));
                    }
                }
            }
            0x0180 => {
                // ResourceMap
                for &c in chunk[hdr_sz.min(chunk.len())..].as_chunks::<4>().0 {
                    res_ids.push(u32::from_le_bytes(c));
                }
            }
            0x0102 if chunk.len() >= 36 => {
                // StartElement
                let name_idx = u32::from_le_bytes([chunk[20], chunk[21], chunk[22], chunk[23]]) as usize;
                let attr_count = u16::from_le_bytes([chunk[28], chunk[29]]) as usize;
                let tag = strings.get(name_idx).map(String::as_str).unwrap_or("");
                let mut a_pos = 36usize;
                for _ in 0..attr_count {
                    if a_pos + 20 > chunk.len() {
                        break;
                    }
                    let aname_idx =
                        u32::from_le_bytes([chunk[a_pos + 4], chunk[a_pos + 5], chunk[a_pos + 6], chunk[a_pos + 7]])
                            as usize;
                    let raw_val_idx =
                        i32::from_le_bytes([chunk[a_pos + 8], chunk[a_pos + 9], chunk[a_pos + 10], chunk[a_pos + 11]]);
                    let val_type = chunk[a_pos + 15];
                    let val_data = u32::from_le_bytes([
                        chunk[a_pos + 16],
                        chunk[a_pos + 17],
                        chunk[a_pos + 18],
                        chunk[a_pos + 19],
                    ]);
                    let aname = strings.get(aname_idx).map(String::as_str).unwrap_or("");
                    let res_id = res_ids.get(aname_idx).copied().unwrap_or(0);
                    let str_val = if raw_val_idx >= 0 {
                        strings.get(raw_val_idx as usize).cloned()
                    } else if val_type == 3 {
                        strings.get(val_data as usize).cloned()
                    } else {
                        None
                    };
                    match tag {
                        "manifest" => {
                            if aname == "package" {
                                info.package_id = str_val;
                            } else if aname == "split" || aname == "configForSplit" {
                                info.is_split = true;
                            } else if res_id == 0x0101_021C || aname == "versionName" {
                                info.version_name = str_val;
                            } else if res_id == 0x0101_021B || aname == "versionCode" {
                                info.version_code = i64::from(val_data);
                            }
                        }
                        "uses-sdk" => {
                            if res_id == 0x0101_020C || aname == "minSdkVersion" {
                                info.min_sdk = i64::from(val_data);
                            }
                        }
                        "application" => {
                            if (res_id == 0x0101_0001 || aname == "label")
                                && val_type == 3
                                && let Some(s) = str_val
                            {
                                info.label = Some(s);
                            }
                        }
                        _ => {}
                    }
                    a_pos += 20;
                }
            }
            _ => {}
        }
        pos += csize;
    }
    Some(info)
}

// ── Minimal Pure-Rust RFC 1951 DEFLATE Inflate (for compressed APK manifests)

struct BitReader<'a> {
    data: &'a [u8],
    byte_pos: usize,
    bit_buf: u32,
    bit_cnt: u8,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            byte_pos: 0,
            bit_buf: 0,
            bit_cnt: 0,
        }
    }

    fn read_bits(&mut self, n: u8) -> Option<u32> {
        while self.bit_cnt < n {
            if self.byte_pos >= self.data.len() {
                return None;
            }
            self.bit_buf |= u32::from(self.data[self.byte_pos]) << self.bit_cnt;
            self.byte_pos += 1;
            self.bit_cnt += 8;
        }
        let val = self.bit_buf & ((1u32 << n) - 1);
        self.bit_buf >>= n;
        self.bit_cnt -= n;
        Some(val)
    }

    fn align_byte(&mut self) {
        let drop = self.bit_cnt % 8;
        self.bit_buf >>= drop;
        self.bit_cnt -= drop;
    }
}

struct HuffTree {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl HuffTree {
    fn from_lengths(lengths: &[u8]) -> Option<Self> {
        let mut counts = [0u16; 16];
        for &len in lengths {
            if len as usize >= 16 {
                return None;
            }
            if len > 0 {
                counts[len as usize] += 1;
            }
        }
        let mut offsets = [0u16; 16];
        let mut total = 0u16;
        for bits in 1..16 {
            offsets[bits] = total;
            total = total.checked_add(counts[bits])?;
        }
        let mut symbols = vec![0u16; total as usize];
        for (sym, &len) in lengths.iter().enumerate() {
            if len > 0 {
                let idx = offsets[len as usize] as usize;
                symbols[idx] = sym as u16;
                offsets[len as usize] += 1;
            }
        }
        Some(Self { counts, symbols })
    }

    fn decode(&self, br: &mut BitReader<'_>) -> Option<u16> {
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0i32;
        for bits in 1..16 {
            code |= br.read_bits(1)? as i32;
            let count = i32::from(self.counts[bits]);
            if code - count < first {
                return self.symbols.get((index + (code - first)) as usize).copied();
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        None
    }
}

fn inflate_raw(data: &[u8], max_out: usize) -> Option<Vec<u8>> {
    const LEN_BASE: [usize; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227,
        258,
    ];
    const LEN_EXTRA: [u8; 29] = [
        0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
    ];
    const DIST_BASE: [usize; 30] = [
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097,
        6145, 8193, 12289, 16385, 24577,
    ];
    const DIST_EXTRA: [u8; 30] = [
        0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13,
    ];
    const CL_ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

    let mut br = BitReader::new(data);
    let mut out = Vec::new();
    loop {
        let bfinal = br.read_bits(1)?;
        let btype = br.read_bits(2)?;
        match btype {
            0 => {
                br.align_byte();
                let len = br.read_bits(16)? as usize;
                let nlen = br.read_bits(16)? as usize;
                if (len ^ 0xFFFF) != nlen || out.len() + len > max_out {
                    return None;
                }
                for _ in 0..len {
                    out.push(br.read_bits(8)? as u8);
                }
            }
            1 | 2 => {
                let (lit_tree, dist_tree) = if btype == 1 {
                    let mut ll = [0u8; 288];
                    ll[..144].fill(8);
                    ll[144..256].fill(9);
                    ll[256..280].fill(7);
                    ll[280..288].fill(8);
                    (HuffTree::from_lengths(&ll)?, HuffTree::from_lengths(&[5u8; 32])?)
                } else {
                    let hlit = br.read_bits(5)? as usize + 257;
                    let hdist = br.read_bits(5)? as usize + 1;
                    let hclen = br.read_bits(4)? as usize + 4;
                    let mut cl = [0u8; 19];
                    for i in 0..hclen {
                        cl[CL_ORDER[i]] = br.read_bits(3)? as u8;
                    }
                    let cl_tree = HuffTree::from_lengths(&cl)?;
                    let mut lengths = Vec::with_capacity(hlit + hdist);
                    while lengths.len() < hlit + hdist {
                        let sym = cl_tree.decode(&mut br)?;
                        match sym {
                            0..=15 => lengths.push(sym as u8),
                            16 => {
                                let prev = *lengths.last()?;
                                let rep = br.read_bits(2)? as usize + 3;
                                lengths.extend(std::iter::repeat_n(prev, rep));
                            }
                            17 => {
                                let rep = br.read_bits(3)? as usize + 3;
                                lengths.extend(std::iter::repeat_n(0, rep));
                            }
                            18 => {
                                let rep = br.read_bits(7)? as usize + 11;
                                lengths.extend(std::iter::repeat_n(0, rep));
                            }
                            _ => return None,
                        }
                    }
                    if lengths.len() != hlit + hdist {
                        return None;
                    }
                    (
                        HuffTree::from_lengths(&lengths[..hlit])?,
                        HuffTree::from_lengths(&lengths[hlit..])?,
                    )
                };
                loop {
                    let sym = lit_tree.decode(&mut br)?;
                    match sym {
                        0..=255 => {
                            if out.len() >= max_out {
                                return None;
                            }
                            out.push(sym as u8);
                        }
                        256 => break,
                        257..=285 => {
                            let li = (sym - 257) as usize;
                            let length = LEN_BASE[li] + br.read_bits(LEN_EXTRA[li])? as usize;
                            let di = dist_tree.decode(&mut br)? as usize;
                            if di >= 30 {
                                return None;
                            }
                            let dist = DIST_BASE[di] + br.read_bits(DIST_EXTRA[di])? as usize;
                            if dist == 0 || dist > out.len() || out.len() + length > max_out {
                                return None;
                            }
                            for _ in 0..length {
                                let b = out[out.len() - dist];
                                out.push(b);
                            }
                        }
                        _ => return None,
                    }
                }
            }
            _ => return None,
        }
        if bfinal == 1 {
            break;
        }
    }
    Some(out)
}

// ── AgentBrain: Online LLR Naive Bayes Learner + Scoring + Mod Blocker ─────

const STOP_WORDS: &[&str] = &[
    "دانلود",
    "اهنگ",
    "آهنگ",
    "موزیک",
    "ترانه",
    "جدید",
    "برنامه",
    "اپلیکیشن",
    "نسخه",
    "ورژن",
    "رایگان",
    "لینک",
    "مستقیم",
    "فایل",
    "اصلی",
    "کامل",
    "برای",
    "اندروید",
    "ویندوز",
    "download",
    "song",
    "music",
    "mp3",
    "m4a",
    "app",
    "apk",
    "exe",
    "msi",
    "free",
    "new",
    "latest",
    "version",
    "official",
    "for",
    "android",
    "windows",
    "the",
    "and",
    "with",
    "from",
    "full",
];

const BLOCKED_MOD_TERMS: &[&str] = &[
    "crack",
    "cracked",
    "modded",
    "hack",
    "hacked",
    "cheat",
    "lucky patcher",
    "unlocked mod",
    "کرک",
    "مودشده",
    "هک",
];

pub fn extract_brain_tokens(text: &str) -> Vec<String> {
    let mut set = BTreeSet::new();
    for raw in text.split(|c: char| !c.is_alphanumeric()) {
        let tok = raw.to_lowercase();
        if tok.chars().count() < 3 || tok.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        if STOP_WORDS.contains(&tok.as_str()) {
            continue;
        }
        set.insert(tok);
        if set.len() >= 24 {
            break;
        }
    }
    set.into_iter().collect()
}

pub fn check_mod_block(kind: &str, text: &str) -> Option<&'static str> {
    if kind != "app" {
        return None;
    }
    let lower = text.to_lowercase();
    for term in BLOCKED_MOD_TERMS {
        if lower.contains(term) {
            return Some("نسخه‌های کرک یا مودشده به‌دلیل امنیت مسدود می‌شوند.");
        }
    }
    None
}

pub fn score_with_brain(kind: &str, brain: &Value, title: &str, url: &str, has_meta: bool) -> (i32, Vec<String>) {
    let mut score: f64 = 55.0;
    let mut reasons: Vec<String> = Vec::new();
    if let Some(block) = check_mod_block(kind, &format!("{title} {url}")) {
        return (5, vec![block.to_owned()]);
    }
    if url.starts_with("https://") {
        score += 10.0;
        reasons.push("لینک HTTPS معتبر".into());
    }
    if has_meta {
        score += 12.0;
        reasons.push("متادیتای فایل/صفحه شناسایی شد".into());
    }
    let yes = brain.get("yes").and_then(Value::as_f64).unwrap_or(0.0);
    let no = brain.get("no").and_then(Value::as_f64).unwrap_or(0.0);
    let features = brain.get("f").and_then(Value::as_object);
    if yes + no >= 2.0
        && let Some(fmap) = features
    {
        let tokens = extract_brain_tokens(&format!("{title} {url}"));
        let mut llr = 0.0;
        for tok in tokens {
            if let Some(arr) = fmap.get(&tok).and_then(Value::as_array) {
                let fy = arr.first().and_then(Value::as_f64).unwrap_or(0.0);
                let fn_ = arr.get(1).and_then(Value::as_f64).unwrap_or(0.0);
                let p_y = (fy + 1.0) / (yes + 2.0);
                let p_n = (fn_ + 1.0) / (no + 2.0);
                llr += (p_y / p_n).ln();
            }
        }
        let delta = (llr * 6.0).clamp(-30.0, 30.0);
        score += delta;
        if delta > 3.0 {
            reasons.push("هم‌راستا با انتخاب‌های تأییدشدهٔ مدیر".into());
        } else if delta < -3.0 {
            reasons.push("مشابه موارد ردشدهٔ قبلی".into());
        }
    }
    (score.round().clamp(0.0, 100.0) as i32, reasons)
}

pub fn update_brain_model(mut brain: Value, title: &str, url: &str, approved: bool) -> Value {
    if !brain.is_object() {
        brain = json!({ "v": 2, "yes": 0, "no": 0, "f": {} });
    }
    let key = if approved { "yes" } else { "no" };
    let cur = brain.get(key).and_then(Value::as_i64).unwrap_or(0);
    brain[key] = json!(cur + 1);
    if !brain["f"].is_object() {
        brain["f"] = json!({});
    }
    let tokens = extract_brain_tokens(&format!("{title} {url}"));
    if let Some(fmap) = brain["f"].as_object_mut() {
        for tok in tokens {
            let entry = fmap.entry(tok).or_insert_with(|| json!([0, 0]));
            if let Some(arr) = entry.as_array_mut() {
                let idx = usize::from(!approved);
                if let Some(slot) = arr.get_mut(idx) {
                    *slot = json!(slot.as_i64().unwrap_or(0) + 1);
                }
            }
        }
    }
    brain
}

/// Inspect Linux host memory (`/proc/meminfo`) for local Qwen3 GGUF model capacity checks.
pub fn host_resources_json() -> Value {
    let mut ram_bytes: u64 = 0;
    let mut avail_bytes: u64 = 0;
    if let Ok(meminfo) = std::fs::read_to_string("/proc/meminfo") {
        for line in meminfo.lines() {
            if let Some(rest) = line.strip_prefix("MemTotal:") {
                let kb: u64 = rest.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(0);
                ram_bytes = kb.saturating_mul(1024);
            } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
                let kb: u64 = rest.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(0);
                avail_bytes = kb.saturating_mul(1024);
            }
        }
    }
    let arch = std::env::consts::ARCH;
    let supported = matches!(arch, "x86_64" | "aarch64");
    let catalog = [
        ("qwen3-0.6b", 484_000_000u64, 1536u64, 768u64),
        ("qwen3-1.7b", 1_280_000_000u64, 3072u64, 1536u64),
        ("qwen3-4b", 2_680_000_000u64, 6144u64, 3072u64),
    ];
    let mut models = Vec::new();
    let mut recommended: Option<&str> = None;
    for (id, size, min_ram_mb, min_free_mb) in catalog {
        let fits = supported && ram_bytes >= min_ram_mb * 1_048_576 && avail_bytes >= min_free_mb * 1_048_576;
        if fits {
            recommended = Some(id);
        }
        models.push(json!({
            "id": id,
            "size": size,
            "min_ram": min_ram_mb * 1_048_576,
            "min_free": min_free_mb * 1_048_576,
            "fits": fits,
        }));
    }
    json!({
        "arch": arch,
        "supported": supported,
        "ram": ram_bytes,
        "available": avail_bytes,
        "mem_total_mb": ram_bytes / 1_048_576,
        "mem_avail_mb": avail_bytes / 1_048_576,
        "recommended": recommended,
        "recommended_model": recommended,
        "models": models,
    })
}
