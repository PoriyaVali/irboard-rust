//! The file `scripts/export_php_irboard.py` writes: one JSON object per line.
//!
//! The first line holds what PHP Irboard keeps outside its database (settings, `.env`, lists in files), then come the
//! tables row by row as they are in MariaDB, and the last line says how many rows each table had.

use crate::services::calendar;
use laravel::time::{Timestamp, civil::DateTime};
use serde_json::{Map, Value};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufRead, BufReader, Seek, SeekFrom},
    path::{Path, PathBuf},
};

const VERSION: i64 = 3;
/// Rows that are read, and written, together. SQLite takes 32,766 values in a statement, the widest table has 36 columns.
const BATCH: usize = 500;

pub struct Dump {
    path: PathBuf,
    head: Map<String, Value>,
    tables: BTreeMap<String, Place>,
}

struct Place {
    from: u64,
    rows: usize,
}

fn refuse(why: impl Into<String>) -> laravel::Error {
    laravel::abort_with(422, why.into())
}

impl Dump {
    /// Reads the file once from end to end: a table that is missing or cut off is found before anything is written.
    pub fn open(path: &Path) -> laravel::Result<Self> {
        let unreadable = |error| refuse(format!("فایل {} خوانده نمی‌شود: {error}", path.display()));
        let mut file = BufReader::new(File::open(path).map_err(unreadable)?);
        let mut line = Vec::new();
        let mut at = file.read_until(b'\n', &mut line).map_err(unreadable)? as u64;
        let head = serde_json::from_slice::<Map<String, Value>>(&line)
            .ok()
            .filter(|head| head.get("irboard").and_then(Value::as_str) == Some("php-export"))
            .ok_or_else(|| {
                refuse(
                    "این فایل خروجیِ نسخهٔ PHP ایربرد با قالب تازه نیست. فایل را با اسکریپت \
                     scripts/export_php_irboard.py همین نسخه دوباره بسازید؛ فایل‌های قدیمی مقدار خالی (NULL) و \
                     شمارهٔ نودها را نگه نمی‌داشتند.",
                )
            })?;
        let version = head.get("version").and_then(Value::as_i64).unwrap_or(0);
        if version != VERSION {
            return Err(refuse(format!(
                "قالب فایل {version} است و این نسخه قالب {VERSION} را می‌خواند. خروجی را با اسکریپت همین نسخه بگیرید."
            )));
        }

        let mut tables: BTreeMap<String, Place> = BTreeMap::new();
        let mut table = String::new();
        let mut counted = None;
        for number in 2.. {
            line.clear();
            let length = file.read_until(b'\n', &mut line).map_err(unreadable)?;
            if length == 0 {
                break;
            }
            match table_of(&line) {
                _ if counted.is_some() => return Err(refuse(format!("سطر {number} پس از پایان فایل آمده است."))),
                Some(name) if name == table => {
                    if let Some(place) = tables.get_mut(&table) {
                        place.rows += 1;
                    }
                }
                Some(name) => {
                    table = name.to_owned();
                    if tables.insert(table.clone(), Place { from: at, rows: 1 }).is_some() {
                        return Err(refuse(format!("جدول {table} دو بار در فایل آمده است.")));
                    }
                }
                None => {
                    counted = serde_json::from_slice::<Map<String, Value>>(&line)
                        .ok()
                        .and_then(|mut last| last.remove("end"))
                        .and_then(|end| serde_json::from_value::<BTreeMap<String, usize>>(end).ok());
                    if counted.is_none() {
                        return Err(refuse(format!("سطر {number} فایل خوانا نیست.")));
                    }
                }
            }
            at += length as u64;
        }
        let Some(counted) = counted else {
            return Err(refuse("فایل ناقص است: سطر پایانی ندارد. خروجی را دوباره بگیرید."));
        };
        for (name, rows) in counted {
            let place = tables.entry(name.clone()).or_insert(Place { from: at, rows: 0 });
            if place.rows != rows {
                return Err(refuse(format!(
                    "فایل ناقص است: جدول {name} باید {rows} سطر داشته باشد ولی {} سطر دارد.",
                    place.rows
                )));
            }
        }
        Ok(Self {
            path: path.to_owned(),
            head,
            tables,
        })
    }

    /// A part of the first line: `env`, `config`, `themes`, …
    pub fn head(&self, part: &str) -> &Value {
        self.head.get(part).unwrap_or(&Value::Null)
    }

    /// Every table of the panel with its number of rows.
    pub fn tables(&self) -> impl Iterator<Item = (&str, usize)> {
        self.tables.iter().map(|(name, place)| (name.as_str(), place.rows))
    }

    /// The rows of a table in the order of their ids; none when the panel has no such table.
    pub fn rows(&self, table: &str) -> laravel::Result<Rows> {
        let mut file = BufReader::with_capacity(1 << 16, File::open(&self.path)?);
        let place = self.tables.get(table);
        if let Some(place) = place {
            file.seek(SeekFrom::Start(place.from))?;
        }
        Ok(Rows {
            file,
            left: place.map_or(0, |place| place.rows),
            line: Vec::new(),
        })
    }
}

/// The table a line belongs to. The exporter writes the name in front, so that the row need not be read for it.
fn table_of(line: &[u8]) -> Option<&str> {
    let name = line.strip_prefix(b"{\"table\":\"")?;
    let end = name.iter().position(|byte| *byte == b'"')?;
    str::from_utf8(&name[..end]).ok()
}

pub struct Rows {
    file: BufReader<File>,
    left: usize,
    line: Vec<u8>,
}

impl Rows {
    /// The next rows, or None after the last.
    pub fn batch(&mut self) -> laravel::Result<Option<Vec<Row>>> {
        let rows: Vec<Row> = self.by_ref().take(BATCH).collect::<laravel::Result<_>>()?;
        Ok((!rows.is_empty()).then_some(rows))
    }
}

impl Iterator for Rows {
    type Item = laravel::Result<Row>;

    fn next(&mut self) -> Option<Self::Item> {
        self.left = self.left.checked_sub(1)?;
        self.line.clear();
        let read = self
            .file
            .read_until(b'\n', &mut self.line)
            .map_err(laravel::Error::from)
            .and_then(|_| Ok(serde_json::from_slice::<Line>(&self.line)?));
        Some(read.map(|line| Row(line.row)))
    }
}

#[derive(serde::Deserialize)]
struct Line {
    row: Map<String, Value>,
}

/// A row of a PHP table. A column the panel does not have yet counts as NULL.
#[derive(Debug, Clone, Default)]
pub struct Row(pub Map<String, Value>);

impl Row {
    pub fn value(&self, column: &str) -> Option<&Value> {
        self.0.get(column).filter(|value| !value.is_null())
    }

    /// NULL, and what is no number, is 0.
    pub fn int(&self, column: &str) -> i64 {
        self.maybe_int(column).unwrap_or(0)
    }

    pub fn maybe_int(&self, column: &str) -> Option<i64> {
        match self.value(column)? {
            Value::Number(number) => number.as_i64().or_else(|| number.as_f64().map(|number| number as i64)),
            Value::String(text) => {
                let text = text.trim();
                text.parse()
                    .ok()
                    .or_else(|| text.parse::<f64>().ok().map(|number| number as i64))
            }
            Value::Bool(yes) => Some(i64::from(*yes)),
            _ => None,
        }
    }

    /// When something ends: NULL is never. What is no number has ended, so that nothing lasts for ever by mistake.
    pub fn end(&self, column: &str) -> Option<i64> {
        self.value(column).map(|_| self.int(column))
    }

    /// For the columns that are narrower here; what does not fit becomes the nearest number that does.
    pub fn small(&self, column: &str) -> i32 {
        self.maybe_small(column).unwrap_or(0)
    }

    pub fn maybe_small(&self, column: &str) -> Option<i32> {
        self.maybe_int(column).map(clamp)
    }

    pub fn id(&self, column: &str) -> u64 {
        u64::try_from(self.int(column)).unwrap_or(0)
    }

    /// An id that is set: PHP writes both NULL and 0 for none.
    pub fn maybe_id(&self, column: &str) -> Option<u64> {
        Some(self.id(column)).filter(|id| *id != 0)
    }

    pub fn flag(&self, column: &str) -> bool {
        self.int(column) != 0
    }

    pub fn text(&self, column: &str) -> String {
        self.maybe_text(column).unwrap_or_default()
    }

    /// None for NULL and for an empty text.
    pub fn maybe_text(&self, column: &str) -> Option<String> {
        let text = match self.value(column)? {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        (!text.is_empty()).then_some(text)
    }

    /// A column that holds JSON as text; Null when it does not.
    pub fn json(&self, column: &str) -> Value {
        match self.value(column) {
            Some(Value::String(text)) => serde_json::from_str(text).unwrap_or_default(),
            Some(other) => other.clone(),
            None => Value::Null,
        }
    }

    /// A list kept as JSON, as text again; `[]` when there is none.
    pub fn list(&self, column: &str) -> String {
        Some(self.json(column))
            .filter(Value::is_array)
            .map_or_else(|| "[]".to_owned(), |list| list.to_string())
    }

    /// Seconds, from a number or from the date and time MariaDB has in PHP's time zone.
    pub fn maybe_time(&self, column: &str) -> Option<i64> {
        self.maybe_int(column).or_else(|| {
            let text = self.maybe_text(column)?;
            let at = text.replacen(' ', "T", 1).parse::<DateTime>().ok()?;
            Some(at.in_tz(calendar::ZONE).ok()?.timestamp().as_second())
        })
    }

    pub fn time(&self, column: &str) -> i64 {
        self.maybe_time(column).unwrap_or(0)
    }

    /// For `created_at` and `updated_at`.
    pub fn stamp(&self, column: &str) -> Timestamp {
        stamp(self.time(column))
    }
}

pub fn stamp(seconds: i64) -> Timestamp {
    Timestamp::from_second(seconds).unwrap_or(Timestamp::UNIX_EPOCH)
}

pub fn clamp(number: i64) -> i32 {
    i32::try_from(number).unwrap_or(if number < 0 { i32::MIN } else { i32::MAX })
}
