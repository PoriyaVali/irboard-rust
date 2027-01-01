//! Help articles and announcements, as customers read them.
//!
//! An article may hold parts only subscribers may see, between `<!--access start-->` and
//! `<!--access end-->`, and the reader's own link in place of `{{subscribeUrl}}` and its relatives.

use super::{auth_api, settings, subscription_links};
use crate::models::{KnowledgeArticle, Notice, Subscription, User};
use base64::prelude::{BASE64_URL_SAFE_NO_PAD, Engine as _};
use laravel::db::Condition;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Map, Value, json};

const START: &str = "<!--access start-->";
const END: &str = "<!--access end-->";
const NO_ACCESS: &str =
    r#"<div class="v2board-no-access">برای مشاهده مطالب در این قسمت باید اشتراک فعال داشته باشید</div>"#;
/// What PHP's `urlencode` leaves as it is.
const URL: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.');

/// Somebody who reads articles.
pub struct Reader {
    subscribed: bool,
    site: String,
    token: String,
    link: String,
}

impl Reader {
    pub async fn of(user_id: u64) -> laravel::Result<Self> {
        let profile = auth_api::ensure_profile(user_id).await?;
        let now = laravel::now().timestamp().as_second();
        let subscribed = !profile.banned
            && Subscription::first_where(Subscription::user_id.eq(user_id))
                .await?
                .is_some_and(|has| has.quota_bytes > 0 && (has.expires == 0 || has.expires > now));
        let key = auth_api::ensure_access_key(user_id).await?;
        Ok(Self {
            subscribed,
            site: settings::get_or("app_name", "Irboard").await?,
            link: subscription_links::url(&key).await?,
            token: key.token,
        })
    }

    /// An article with PHP's columns, its text as this reader may see it.
    pub fn article(&self, article: &KnowledgeArticle) -> Value {
        json!({
            "id": article.id,
            "language": article.language,
            "category": article.category,
            "title": article.title,
            "body": self.text(&article.body),
            "sort": article.sort,
            "show": i32::from(article.show),
            "created_at": article.created_at.as_second(),
            "updated_at": article.updated_at.as_second(),
        })
    }

    fn text(&self, body: &str) -> String {
        let body = if self.subscribed {
            body.to_owned()
        } else {
            without_private_parts(body)
        };
        body.replace("{{siteName}}", &self.site)
            .replace("{{subscribeUrl}}", &self.link)
            .replace(
                "{{urlEncodeSubscribeUrl}}",
                &utf8_percent_encode(&self.link, URL).to_string(),
            )
            .replace("{{safeBase64SubscribeUrl}}", &BASE64_URL_SAFE_NO_PAD.encode(&self.link))
            .replace("{{subscribeToken}}", &self.token)
    }
}

/// The text with a note in place of every private part. One that is not closed hides the rest.
fn without_private_parts(body: &str) -> String {
    let mut open = String::new();
    let mut rest = body;
    let mut depth = 0_u32;
    loop {
        let next = [(rest.find(START), START), (rest.find(END), END)]
            .into_iter()
            .filter_map(|(at, mark)| Some((at?, mark)))
            .min();
        let Some((at, mark)) = next else {
            if depth == 0 {
                open.push_str(rest);
            }
            return open;
        };
        if depth == 0 {
            open.push_str(&rest[..at]);
        }
        if mark == START {
            if depth == 0 {
                open.push_str(NO_ACCESS);
            }
            depth += 1;
        } else {
            depth = depth.saturating_sub(1);
        }
        rest = &rest[at + mark.len()..];
    }
}

/// The articles customers see, in the order the administrator gave them.
pub async fn shown(language: &str, keyword: &str) -> laravel::Result<Vec<KnowledgeArticle>> {
    let mut found = KnowledgeArticle::query().filter(KnowledgeArticle::show.eq(true));
    if !language.is_empty() {
        found = found.filter(KnowledgeArticle::language.eq(language));
    }
    if !keyword.is_empty() {
        found = found.filter(KnowledgeArticle::title.contains(keyword) | KnowledgeArticle::body.contains(keyword));
    }
    found
        .order_by(KnowledgeArticle::sort.asc())
        .order_by(KnowledgeArticle::id.asc())
        .get()
        .await
}

/// One article, its text as this customer may read it.
pub async fn read(id: u64, user_id: u64) -> laravel::Result<Value> {
    let article = KnowledgeArticle::find(id)
        .await?
        .filter(|article| article.show)
        .ok_or_else(|| laravel::abort_with(404, "مقاله پیدا نشد."))?;
    Ok(Reader::of(user_id).await?.article(&article))
}

/// The list: titles only, under their categories, which come in the order of their first article.
pub async fn grouped(language: &str, keyword: &str) -> laravel::Result<Value> {
    let mut groups = Map::new();
    for article in shown(language, keyword).await? {
        let group = groups
            .entry(article.category.clone())
            .or_insert_with(|| Value::Array(Vec::new()));
        if let Value::Array(group) = group {
            group.push(json!({
                "id": article.id,
                "category": article.category,
                "title": article.title,
                "updated_at": article.updated_at.as_second(),
            }));
        }
    }
    // PHP writes an empty collection as a list.
    Ok(if groups.is_empty() {
        json!([])
    } else {
        Value::Object(groups)
    })
}

pub async fn categories(language: &str) -> laravel::Result<Vec<String>> {
    let mut names: Vec<String> = shown(language, "")
        .await?
        .into_iter()
        .map(|article| article.category)
        .collect();
    names.sort();
    names.dedup();
    Ok(names)
}

// ── Announcements ──────────────────────────────────────────────────────────

/// Announcements for everybody and those for this customer alone.
fn for_customer(user: &User) -> Condition {
    Notice::show.eq(true)
        & (Notice::target_email.is_null()
            | Notice::target_email.eq(Some(String::new()))
            | Notice::target_email.eq(Some(user.email.clone())))
}

/// A page of the announcements, the newest first, and how many there are.
pub async fn notices(user: &User, page: u64, size: u64) -> laravel::Result<(Vec<Notice>, u64)> {
    let found = Notice::query()
        .filter(for_customer(user))
        .order_by(Notice::created_at.desc())
        .order_by(Notice::id.desc())
        .paginate(size.clamp(1, 100))
        .page(page.max(1))
        .await?;
    let total = found.total();
    Ok((found.items().to_vec(), total))
}

pub async fn notice(user: &User, id: u64) -> laravel::Result<Option<Notice>> {
    Notice::query()
        .filter(for_customer(user) & Notice::id.eq(id))
        .first()
        .await
}

/// An announcement with PHP's columns.
pub fn notice_row(notice: &Notice) -> Value {
    json!({
        "id": notice.id,
        "title": notice.title,
        "content": notice.content,
        "show": i32::from(notice.show),
        "img_url": notice.img_url,
        "tags": serde_json::from_str::<Value>(&notice.tags).unwrap_or(Value::Null),
        "target_email": notice.target_email,
        "created_at": notice.created_at.as_second(),
        "updated_at": notice.updated_at.as_second(),
    })
}

#[cfg(test)]
mod tests {
    use super::{NO_ACCESS, Reader, without_private_parts};

    #[test]
    fn private_parts_are_left_out_however_the_marks_are_set() {
        let hidden = |body: &str| without_private_parts(body).replace(NO_ACCESS, "[…]");
        assert_eq!(hidden("الف"), "الف");
        assert_eq!(
            hidden("الف<!--access start-->راز<!--access end-->ب<!--access start-->راز۲<!--access end-->"),
            "الف[…]ب[…]"
        );
        assert_eq!(hidden("الف<!--access start-->راز"), "الف[…]");
        assert_eq!(
            hidden("<!--access start-->۱<!--access start-->۲<!--access end-->۳<!--access end-->ب"),
            "[…]ب"
        );
        assert_eq!(hidden("الف<!--access end-->ب"), "الفب");
    }

    #[test]
    fn a_reader_finds_their_own_link_in_the_text() {
        let reader = Reader {
            subscribed: true,
            site: "نمونه".into(),
            token: "tok".into(),
            link: "https://a.b/s?token=x~y>z".into(),
        };
        assert_eq!(
            reader.text("{{siteName}} {{subscribeToken}} {{subscribeUrl}} {{urlEncodeSubscribeUrl}}"),
            "نمونه tok https://a.b/s?token=x~y>z https%3A%2F%2Fa.b%2Fs%3Ftoken%3Dx%7Ey%3Ez"
        );
        assert_eq!(
            reader.text("{{safeBase64SubscribeUrl}}"),
            "aHR0cHM6Ly9hLmIvcz90b2tlbj14fnk-eg"
        );
    }
}
