//! What PHP Irboard keeps encrypted: the data of the products it sells.

use crate::services::content;
use laravel::crypt::{Cipher, Encrypter};
use serde_json::Value;

/// `APP_KEY` of the PHP panel, if the file has a usable one.
pub struct Key(Option<Encrypter>);

impl Key {
    pub fn of(app_key: &str) -> Self {
        Self(Encrypter::new(app_key, Cipher::Aes256Cbc).ok())
    }

    /// What was sealed; None for no data and for data the key does not open.
    pub fn open(&self, sealed: Option<&str>) -> Option<Value> {
        let plain = self.0.as_ref()?.decrypt_string(sealed?).ok()?;
        serde_json::from_str(&plain).ok()
    }

    /// The same data under this panel's key.
    pub fn reseal(&self, sealed: Option<&str>) -> Option<String> {
        content::seal_json(&self.open(sealed)?).ok()
    }
}
