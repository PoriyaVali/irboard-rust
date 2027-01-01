//! The files of the app's music page: songs in `music/t`, pictures in `music/c`, and songs still arriving in
//! `music-uploads`, all on the panel's storage disk (PHP: `MusicFiles`).
//!
//! A file is named after its own content: the address of a song never changes meaning, the app and the server in Iran
//! may keep a copy for good, and the copy can be checked. The names are long and reach only signed-in accounts.

use crate::services::{
    pcre::{Pcre, re, trim},
    pictures::{self, Kind},
};
use base64::prelude::{BASE64_STANDARD, Engine as _};
use laravel::{abort_with, storage, task};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// Side of a picture on the player page, and of the one in lists.
const LARGE: usize = 800;
const SMALL: usize = 320;

/// What a picture may measure and weigh before it is made smaller here.
const MAX_SIDE: usize = 5000;
const MAX_PICTURE: usize = 12 * 1024 * 1024;

/// Kept free on the disk, which the database and the logs share.
const KEEP_FREE: u64 = 1024 * 1024 * 1024;

/// The folder [name] of the storage disk.
pub fn folder(name: &str) -> laravel::Result<PathBuf> {
    storage::path(name)?.ok_or_else(|| laravel::Error::msg("the storage disk has to be a folder of this server"))
}

/// Where songs (`t`) and pictures (`c`) lie.
pub fn root() -> laravel::Result<PathBuf> {
    folder("music")
}

/// Where songs arrive.
pub fn incoming() -> laravel::Result<PathBuf> {
    folder("music-uploads")
}

/// Where files copied here by hand, or from PHP Irboard, may lie as well.
fn public() -> PathBuf {
    laravel::config().app.public_path("music")
}

/// The file [name], such as `t/….mp3`, if it is there.
pub fn find(name: &str) -> laravel::Result<Option<PathBuf>> {
    Ok([root()?, public()]
        .into_iter()
        .map(|dir| dir.join(name))
        .find(|path| path.is_file()))
}

pub fn size(name: &str) -> laravel::Result<Option<i64>> {
    let size = find(name)?.and_then(|path| path.metadata().ok()).map(|file| file.len());
    Ok(size.and_then(|size| i64::try_from(size).ok()))
}

/// [dir], made if need be; the error names it, because the cure is its owner.
pub fn ready(dir: &Path) -> laravel::Result<&Path> {
    let shown = || {
        let base = &laravel::config().app.base_path;
        dir.strip_prefix(base).unwrap_or(dir).display().to_string()
    };
    if fs::create_dir_all(dir).is_err() && !dir.is_dir() {
        let text = format!("پوشهٔ {} ساخته نشد؛ دسترسی نوشتن به وب‌سرور بدهید", shown());
        return Err(abort_with(500, text));
    }
    if rustix::fs::access(dir, rustix::fs::Access::WRITE_OK).is_err() {
        let text = format!("در پوشهٔ {} نمی‌توان نوشت؛ دسترسی نوشتن به وب‌سرور بدهید", shown());
        return Err(abort_with(500, text));
    }
    Ok(dir)
}

/// Bytes that may still be written, or nothing when the disk does not say.
pub fn room() -> laravel::Result<Option<u64>> {
    let root = root()?;
    let there = root.ancestors().find(|dir| dir.is_dir()).unwrap_or(Path::new("/"));
    let disk = rustix::fs::statvfs(there).ok();
    Ok(disk.map(|disk| (disk.f_bavail * disk.f_frsize).saturating_sub(KEEP_FREE)))
}

/// The files in [dir], as their paths and sizes.
pub fn listed(dir: &Path) -> Vec<(PathBuf, fs::Metadata)> {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    entries
        .filter_map(|entry| Some((entry.path(), entry.metadata().ok()?)))
        .filter(|(_, about)| about.is_file())
        .collect()
}

/// What the songs and pictures take on the disk.
pub fn used() -> laravel::Result<u64> {
    let dirs = [root()?, public()];
    let files = dirs
        .iter()
        .flat_map(|dir| ["t", "c"].map(|kind| listed(&dir.join(kind))));
    Ok(files.flatten().map(|(_, about)| about.len()).sum())
}

pub fn song_name(hash: &str, format: &str) -> String {
    format!("t/{hash}.{format}")
}

/// The picture of list size that belongs to [name].
pub fn small(name: &str) -> String {
    name.strip_suffix(".jpg")
        .map_or_else(|| name.to_owned(), |stem| format!("{stem}-s.jpg"))
}

/// Writes [bytes] to [to], which has its name only once it is whole.
pub fn write(to: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let part = part_of(to);
    fs::write(&part, bytes)
        .and_then(|()| fs::rename(&part, to))
        .inspect_err(|_| {
            let _ = fs::remove_file(&part);
        })
}

fn part_of(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".part");
    name.into()
}

/// Puts the finished upload [from] to [to], from another disk as well.
pub fn place(from: &Path, to: &Path) -> std::io::Result<()> {
    if fs::rename(from, to).is_ok() {
        return Ok(());
    }
    let part = part_of(to);
    let copied = fs::copy(from, &part).and_then(|_| fs::rename(&part, to));
    if copied.is_ok() {
        let _ = fs::remove_file(from);
    } else {
        let _ = fs::remove_file(&part);
    }
    copied
}

/// Puts the finished upload [from] where songs are served; returns its name.
pub fn keep_song(from: &Path, hash: &str, format: &str) -> laravel::Result<String> {
    let name = song_name(hash, format);
    let root = root()?;
    ready(&root.join("t"))?;
    place(from, &root.join(&name)).map_err(|error| {
        tracing::error!(target: "irboard::music", %error, "a song could not be put in its place");
        abort_with(500, "ذخیرهٔ آهنگ ممکن نشد")
    })?;
    Ok(name)
}

pub fn delete(name: &str) -> laravel::Result<()> {
    if !re!(r"^[tc]/[0-9a-f]{24,64}\.(?:mp3|m4a|jpg)$").has(name) {
        return Ok(());
    }
    for dir in [root()?, public()] {
        let _ = fs::remove_file(dir.join(name));
        if name.starts_with("c/") {
            let _ = fs::remove_file(dir.join(small(name)));
        }
    }
    Ok(())
}

// ── Pictures ───────────────────────────────────────────────────────────────

/// A picture that is stored: its name, and the colour the player page takes from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    pub name: String,
    pub colour: Option<String>,
}

/// A picture sent by an admin or found in a song, cut square and stored in two sizes.
pub async fn keep_picture(bytes: Vec<u8>) -> laravel::Result<Kept> {
    let root = root()?;
    task::spawn_blocking(move || keep(&root, &bytes)).await?
}

/// The same for a picture nobody chose: a strange one inside a song is no reason to refuse the song.
pub async fn keep_found_picture(bytes: Vec<u8>) -> laravel::Result<Option<Kept>> {
    match keep_picture(bytes).await {
        Ok(kept) => Ok(Some(kept)),
        Err(error) if error.status() == 422 => Ok(None),
        Err(error) => Err(error),
    }
}

fn keep(root: &Path, bytes: &[u8]) -> laravel::Result<Kept> {
    if bytes.is_empty() || bytes.len() > MAX_PICTURE {
        return Err(abort_with(422, "حجم تصویر بیش از حد مجاز است"));
    }
    let Some((kind, width, height)) = pictures::measure(bytes) else {
        return Err(abort_with(422, "فقط تصویر JPG، PNG یا WebP پذیرفته می‌شود"));
    };
    if width.min(height) < 16 || width.max(height) > MAX_SIDE {
        return Err(abort_with(422, "ابعاد تصویر باید بین ۱۶ تا ۵۰۰۰ پیکسل باشد"));
    }
    let (large, little, colour) = match pictures::read(bytes) {
        Some(picture) => {
            let (large, little) = (picture.square(LARGE), picture.square(SMALL));
            (large.jpeg(85), little.jpeg(82), Some(little.colour()))
        }
        // One of a kind this panel cannot open is kept as it is: every app can.
        None if kind == Kind::Webp => (bytes.to_vec(), bytes.to_vec(), None),
        None => return Err(abort_with(422, "تصویر خوانا نیست")),
    };
    let name = format!("c/{}.jpg", &hex(&Sha256::digest(&large))[..40]);
    ready(&root.join("c"))?;
    for (name, data) in [(name.clone(), large), (small(&name), little)] {
        let to = root.join(name);
        if to.metadata().is_ok_and(|file| file.len() == data.len() as u64) {
            continue;
        }
        write(&to, &data).map_err(|error| {
            tracing::error!(target: "irboard::music", %error, "a picture could not be written");
            abort_with(500, "ذخیرهٔ تصویر ممکن نشد")
        })?;
    }
    Ok(Kept { name, colour })
}

pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        })
}

/// The picture an admin sent as text (base64, with or without a `data:` prefix), or nothing for an empty one.
pub fn decode(data: &str) -> laravel::Result<Option<Vec<u8>>> {
    if trim(data).is_empty() {
        return Ok(None);
    }
    let data = re!(r"(?i)^data:image/[a-z0-9.+-]+;base64,").swap_first(data, "");
    if data.len() > MAX_PICTURE.div_ceil(3) * 4 + 1024 {
        return Err(abort_with(422, "حجم تصویر بیش از حد مجاز است"));
    }
    match from_base64(&data) {
        Some(bytes) if !bytes.is_empty() => Ok(Some(bytes)),
        _ => Err(abort_with(422, "تصویر خوانا نیست")),
    }
}

/// `base64_decode($text, true)`: spaces do not count, and the filling at the end may be missing.
pub fn from_base64(text: &str) -> Option<Vec<u8>> {
    let mut text: Vec<u8> = text.bytes().filter(|byte| !byte.is_ascii_whitespace()).collect();
    while text.last() == Some(&b'=') {
        text.pop();
    }
    while !text.len().is_multiple_of(4) {
        text.push(b'=');
    }
    BASE64_STANDARD.decode(text).ok()
}
