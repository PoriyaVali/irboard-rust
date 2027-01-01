//! What PHP Irboard keeps encrypted: the data of the products it sells.

use crate::services::products;
use laravel::crypt::{Cipher, Encrypter};
use serde_json::{Map, Value};

/// `APP_KEY` of the PHP panel, if the file has a usable one.
pub struct Key(Option<Encrypter>);

impl Key {
    pub fn of(app_key: &str) -> Self {
        Self(Encrypter::new(app_key, Cipher::Aes256Cbc).ok())
    }

    /// What was sealed; None for no data and for data the key does not open.
    pub fn open(&self, sealed: Option<&str>) -> Option<Map<String, Value>> {
        let plain = self.0.as_ref()?.decrypt_string(sealed?).ok()?;
        match serde_json::from_str(&plain).ok()? {
            Value::Object(data) => Some(data),
            // PHP writes an object without anything in it as a list.
            Value::Array(list) if list.is_empty() => Some(Map::new()),
            _ => None,
        }
    }

    /// The same data under this panel's key.
    pub fn reseal(&self, sealed: Option<&str>) -> Option<String> {
        products::seal(self.open(sealed)?).ok()
    }
}
