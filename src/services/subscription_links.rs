//! Link formats used by Irboard's client middleware and subscription helper.
use crate::{
    models::AccessKey,
    services::{access, settings},
};
use base64::prelude::{BASE64_URL_SAFE_NO_PAD, Engine as _};
use hmac::{Hmac, KeyInit, Mac};
use laravel::{cache, time::ToSpan};
use sha1::Sha1;
use sha2::Digest;

pub const DEFAULT_PATH: &str = "/api/v1/client/subscribe";

pub const PATH_CACHE: &str = "irboard:subscribe_path";
pub async fn path() -> laravel::Result<String> {
    if let Ok(Some(path)) = cache::get::<String>(PATH_CACHE).await {
        return Ok(path);
    }
    let path = configured_path().await?;
    let _ = cache::put(PATH_CACHE, &path, 5.minutes()).await;
    Ok(path)
}

async fn configured_path() -> laravel::Result<String> {
    let configured = settings::get_or("subscribe_path", DEFAULT_PATH).await?;
    let value = configured.trim().trim_matches('/');
    if value.is_empty()
        || value.split('/').any(|part| {
            part.is_empty()
                || part == "."
                || part == ".."
                || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
        })
    {
        return Ok(DEFAULT_PATH.into());
    }
    Ok(format!("/{value}"))
}

async fn step() -> laravel::Result<i64> {
    Ok(settings::get_i64("show_subscribe_expire", 5).await?.clamp(1, 525600) * 60)
}

fn signature(key: &AccessKey, step: i64) -> Hmac<Sha1> {
    let mut mac = Hmac::<Sha1>::new_from_slice(key.token.as_bytes()).expect("HMAC supports variable keys");
    mac.update(&(laravel::now().timestamp().as_second() / step).to_be_bytes());
    mac
}

async fn issue(key: &AccessKey) -> laravel::Result<String> {
    match settings::get_i64("show_subscribe_method", 0).await? {
        1 => {
            let index = format!("feed:otp:{}", access::hash(&key.token));
            cache::lock(&format!("{index}:lock"), 10.seconds())?
                .block(5.seconds())
                .get(|| async {
                    if let Some(existing) = cache::get::<String>(&index).await?
                        && cache::get::<String>(&format!("feed:reverse:{existing}"))
                            .await?
                            .is_some()
                    {
                        return Ok(existing);
                    }
                    let token = BASE64_URL_SAFE_NO_PAD.encode(&sha2::Sha256::digest(access::secret().as_bytes())[..24]);
                    cache::put(&format!("feed:reverse:{token}"), &key.token, 24.hours()).await?;
                    cache::put(&index, &token, 24.hours()).await?;
                    Ok(token)
                })
                .await
        }
        2 => {
            let digest = signature(key, step().await?).finalize().into_bytes();
            use std::fmt::Write;
            let mut value = format!("{}:", key.user_id);
            for byte in digest {
                write!(&mut value, "{byte:02x}").expect("string write");
            }
            Ok(BASE64_URL_SAFE_NO_PAD.encode(value))
        }
        _ => Ok(key.token.clone()),
    }
}

pub async fn url(key: &AccessKey) -> laravel::Result<String> {
    let urls = settings::get_or("subscribe_url", "").await?;
    let bases: Vec<_> = urls.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
    let base = if bases.is_empty() {
        settings::get_or("app_url", &laravel::config().app.url).await?
    } else {
        bases[uuid::Uuid::new_v4().as_u128() as usize % bases.len()].to_string()
    };
    Ok(format!(
        "{}{}?token={}",
        base.trim_end_matches('/'),
        path().await?,
        issue(key).await?
    ))
}

pub async fn resolve(token: &str) -> laravel::Result<String> {
    let denied = || laravel::abort(403);
    if token.is_empty() || token.len() > 512 {
        return Err(denied());
    }
    match settings::get_i64("show_subscribe_method", 0).await? {
        1 => {
            let reverse = format!("feed:reverse:{}", token);
            let original = cache::get::<String>(&reverse).await?.ok_or_else(denied)?;
            let index = format!("feed:otp:{}", access::hash(&original));
            cache::lock(&format!("{index}:lock"), 10.seconds())?
                .block(5.seconds())
                .get(|| async {
                    if cache::get::<String>(&index).await?.as_deref() != Some(token) {
                        return Err(denied());
                    }
                    cache::forget(&index).await?;
                    cache::forget(&reverse).await?;
                    Ok(original)
                })
                .await
        }
        2 => {
            let raw = BASE64_URL_SAFE_NO_PAD.decode(token).map_err(|_| denied())?;
            let (id, hex) = std::str::from_utf8(&raw)
                .ok()
                .and_then(|s| s.split_once(':'))
                .ok_or_else(denied)?;
            if hex.len() != 40 || !hex.is_ascii() {
                return Err(denied());
            }
            let uid = id.parse::<u64>().map_err(|_| denied())?;
            let key = AccessKey::first_where(AccessKey::user_id.eq(uid))
                .await?
                .ok_or_else(denied)?;
            let name = format!("feed:timed:{}", access::hash(&format!("{token}:{}", key.token)));
            if !cache::get::<bool>(&name).await?.unwrap_or(false) {
                let bytes = (0..40)
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&hex[i..i + 2], 16))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|_| denied())?;
                let ttl = step().await?;
                signature(&key, ttl).verify_slice(&bytes).map_err(|_| denied())?;
                cache::put(&name, &true, ttl.seconds()).await?;
            }
            Ok(key.token)
        }
        _ => Ok(token.to_owned()),
    }
}
