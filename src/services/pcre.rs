//! Regular expressions as PHP has them, look-around included, under short names for what PHP does with them.
//!
//! The patterns stand where they are used, each compiled once: `re!(r"^\d+$").has(text)`. A pattern that gives up
//! (fancy-regex limits how far it goes back) has found nothing, as with PHP's `@preg_match`.

pub use fancy_regex::Regex;

/// What a pattern found in a text: the whole match and its groups.
pub type Captures<'t> = fancy_regex::Captures<'t, str>;

/// The regular expression written here, compiled at its first use.
#[macro_export]
macro_rules! re {
    ($pattern:expr) => {{
        static PATTERN: std::sync::LazyLock<$crate::services::pcre::Regex> =
            std::sync::LazyLock::new(|| $crate::services::pcre::Regex::new($pattern).expect("a valid pattern"));
        &*PATTERN
    }};
}
pub use re;

/// What PHP calls `preg_match`, `preg_match_all`, `preg_replace`, `preg_replace_callback` and `preg_split`.
pub trait Pcre {
    fn has(&self, text: &str) -> bool;
    /// The groups of the first match.
    fn first<'t>(&self, text: &'t str) -> Option<Captures<'t>>;
    /// Group [n] of the first match, empty when the group took no part in it.
    fn group(&self, text: &str, n: usize) -> Option<String>;
    fn every<'t>(&self, text: &'t str) -> Vec<Captures<'t>>;
    fn count(&self, text: &str) -> usize;
    /// Every match replaced by [with], in which `$1` or `${1}` stands for a group.
    fn swap(&self, text: &str, with: &str) -> String;
    fn swap_first(&self, text: &str, with: &str) -> String;
    fn swap_with(&self, text: &str, with: impl FnMut(&Captures) -> String) -> String;
    fn cut<'t>(&self, text: &'t str) -> Vec<&'t str>;
}

impl Pcre for Regex {
    fn has(&self, text: &str) -> bool {
        self.is_match(text).unwrap_or(false)
    }

    fn first<'t>(&self, text: &'t str) -> Option<Captures<'t>> {
        self.captures(text).ok().flatten()
    }

    fn group(&self, text: &str, n: usize) -> Option<String> {
        self.first(text).map(|found| found.part(n).to_owned())
    }

    fn every<'t>(&self, text: &'t str) -> Vec<Captures<'t>> {
        self.captures_iter(text).map_while(Result::ok).collect()
    }

    fn count(&self, text: &str) -> usize {
        self.find_iter(text).map_while(Result::ok).count()
    }

    fn swap(&self, text: &str, with: &str) -> String {
        match self.try_replacen(text, 0, with) {
            Ok(changed) => changed.into_owned(),
            Err(_) => text.to_owned(),
        }
    }

    fn swap_first(&self, text: &str, with: &str) -> String {
        match self.try_replacen(text, 1, with) {
            Ok(changed) => changed.into_owned(),
            Err(_) => text.to_owned(),
        }
    }

    fn swap_with(&self, text: &str, with: impl FnMut(&Captures) -> String) -> String {
        match self.try_replacen(text, 0, with) {
            Ok(changed) => changed.into_owned(),
            Err(_) => text.to_owned(),
        }
    }

    fn cut<'t>(&self, text: &'t str) -> Vec<&'t str> {
        self.split(text).map_while(Result::ok).collect()
    }
}

/// A group of a match as PHP gives it: empty when it took no part.
pub trait Part<'t> {
    fn part(&self, n: usize) -> &'t str;
}

impl<'t> Part<'t> for Captures<'t> {
    fn part(&self, n: usize) -> &'t str {
        self.get(n).map_or("", |group| group.as_str())
    }
}

/// `trim()`: PHP's own six characters, not every space there is.
pub fn trim(text: &str) -> &str {
    text.trim_matches([' ', '\t', '\n', '\r', '\0', '\x0B'])
}

/// `basename()`: what follows the last slash, slashes at the end aside.
pub fn basename(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or("")
}

/// `mb_substr($text, 0, $n)`.
pub fn cut(text: &str, n: usize) -> &str {
    text.char_indices().nth(n).map_or(text, |(at, _)| &text[..at])
}

/// `mb_strlen()`.
pub fn length(text: &str) -> usize {
    text.chars().count()
}

/// [text], or nothing when it is empty: PHP's `?:` with null.
pub fn filled(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}
