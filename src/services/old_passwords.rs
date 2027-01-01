//! Passwords of accounts that came from another panel.
//!
//! PHP Irboard checks the hashes of the panels it took accounts from as they are: MD5, SHA-256, and MD5 with a salt
//! behind the password (`Helper::multiPasswordVerify`). They are kept here with the name of their algorithm in front.
//! The first login with the right password puts a bcrypt hash in their place, which is the only kind the framework
//! checks by itself.

use super::{auth_api::constant_time_eq, node_crypto};
use crate::models::User;
use laravel::{
    hash::{self, PasswordHash},
    model::update,
};
use sha2::{Digest, Sha256};

const ALGORITHMS: [&str; 3] = ["md5", "sha256", "md5salt"];

/// What to store for a hash of PHP Irboard.
pub fn keep(algorithm: &str, salt: &str, hash: &str) -> PasswordHash {
    if ALGORITHMS.contains(&algorithm) {
        format!("{algorithm}${salt}${hash}").into()
    } else {
        hash.into()
    }
}

/// Algorithm, salt and hash of a stored password that is not a bcrypt hash.
fn parts(stored: &str) -> Option<(&str, &str, &str)> {
    let (algorithm, rest) = stored.split_once('$')?;
    let (salt, hash) = rest.rsplit_once('$')?;
    ALGORITHMS.contains(&algorithm).then_some((algorithm, salt, hash))
}

/// Whether the password is the one that was stored, whatever it was hashed with.
pub async fn check(password: &str, stored: &PasswordHash) -> bool {
    let Some((algorithm, salt, hash)) = parts(stored.as_ref()) else {
        return hash::check(password, stored).await;
    };
    let made = match algorithm {
        "md5salt" => node_crypto::md5_hex(format!("{password}{salt}").as_bytes()),
        "sha256" => node_crypto::hex_lower(&Sha256::digest(password)),
        _ => node_crypto::md5_hex(password.as_bytes()),
    };
    constant_time_eq(made.as_bytes(), hash.as_bytes())
}

/// Puts a bcrypt hash in the place of an old one. The password has been checked.
pub async fn renew(user: &User, password: &str) -> laravel::Result<()> {
    // bcrypt reads 72 bytes: a longer password stays as it is stored.
    if parts(user.password.as_ref()).is_some() && password.len() <= hash::MAX_PASSWORD_BYTES {
        let mut user = User::find_or_fail(user.id).await?;
        update!(user { password }).await?;
    }
    Ok(())
}

/// Before the framework checks a login by itself: it knows no hash but bcrypt.
pub async fn prepare(email: &str, password: &str) -> laravel::Result<()> {
    if let Some(user) = User::first_where(User::email.eq(email.trim().to_lowercase())).await?
        && parts(user.password.as_ref()).is_some()
        && check(password, &user.password).await
    {
        renew(&user, password).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[laravel::test]
    async fn hashes_of_other_panels_are_checked_as_php_does() {
        for (algorithm, salt, hash) in [
            ("md5", "", "1a1dc91c907325c69271ddf0c944bc72"),
            (
                "sha256",
                "",
                "d74ff0ee8da3b9806b18c877dbf29bbde50b5bd8e4dad7a3a725000feb82e8f1",
            ),
            ("md5salt", "a$b", "632b712330045b34cba2cfa5bb2991c7"),
        ] {
            let stored = keep(algorithm, salt, hash);
            assert!(check("pass", &stored).await, "{algorithm}");
            for wrong in ["Pass", "", "passa$b", hash] {
                assert!(!check(wrong, &stored).await, "{algorithm} {wrong}");
            }
        }
        // Without an algorithm the hash is bcrypt's own.
        let bcrypt = "$2y$04$QW6/H6t.ze0LAKhe.m9faurbtZqslF2W3/NvBvbPYm3N554Mhn.DS";
        let stored = keep("", "", bcrypt);
        assert_eq!(stored.as_ref(), bcrypt);
        assert!(check("pass", &stored).await && !check("Pass", &stored).await);
    }
}
