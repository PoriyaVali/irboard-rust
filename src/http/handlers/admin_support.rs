//! Tickets, articles and announcements for who answers and writes them: administrators, and resellers
//! for the customers they brought.

use super::admin_users::paging;
use crate::{
    http::input::{Query, asked, asked_number, id, text, token_in, token_in_query},
    models::{KnowledgeArticle, Notice, User},
    services::{
        articles,
        auth_api::{self, ApiUser},
        protocols::{val_to_bool, val_to_i64, val_to_u64},
        tickets::{self, Reader, Search},
    },
};
use axum::{extract::Query as UrlQuery, http::HeaderMap};
use laravel::{
    db,
    model::{create, update},
    prelude::*,
};
use serde_json::{Value, json};

fn done() -> Json<Value> {
    Json(json!({ "data": true }))
}

fn refused(message: &str) -> laravel::Error {
    laravel::abort_with(422, message)
}

// ── Tickets ────────────────────────────────────────────────────────────────

/// The tickets a member of staff answers: an administrator all, a reseller those of its customers.
fn answered_by(staff: &ApiUser) -> Search {
    if staff.is_admin {
        Search::everything()
    } else {
        Search::of_customers_of(staff.user.id)
    }
}

async fn conversation(found: &Search, id: u64) -> laravel::Result<Json<Value>> {
    let ticket = found.find(id).await?;
    Ok(Json(
        json!({ "data": tickets::conversation(&ticket, Reader::Support).await? }),
    ))
}

pub async fn ticket_fetch(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, token_in_query(&query)).await?;
    let mut found = Search::everything();
    if let Some(id) = asked_number(&query, "id") {
        return conversation(&found, id).await;
    }
    if let Some(status) = asked_number(&query, "status") {
        found = found.closed(status != 0);
    }
    // The page asks for one or several states: `reply_status[]=0&reply_status[]=1`.
    let states: Vec<i64> = query
        .iter()
        .filter(|(name, _)| name.starts_with("reply_status"))
        .flat_map(|(_, values)| values.split(','))
        .filter_map(|state| state.trim().parse().ok())
        .collect();
    if !states.is_empty() {
        found = found.in_turn(states);
    }
    // An address nobody has does not narrow the list, as in PHP.
    if !asked(&query, "email").is_empty()
        && let Some(user) = User::first_where(User::email.eq(asked(&query, "email"))).await?
    {
        found = found.only(db::col("tickets.user_id").eq(user.id as i64));
    }
    let (page, size) = paging(&query);
    Ok(Json(
        json!({ "data": found.page_of_activity(page, size).await?, "total": found.count().await? }),
    ))
}

pub async fn ticket_reply(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let admin = auth_api::require_admin(&headers, token_in(&body)).await?;
    tickets::answer(id(&body, "id"), admin.user.id, text(&body, "message")).await?;
    Ok(done())
}

pub async fn ticket_close(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, token_in(&body)).await?;
    let ticket = Search::everything().find(id(&body, "id")).await?;
    tickets::close(ticket.id).await?;
    Ok(done())
}

pub async fn staff_ticket_fetch(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    let staff = auth_api::require_staff(&headers, token_in_query(&query)).await?;
    let mut found = answered_by(&staff);
    if let Some(id) = asked_number(&query, "id") {
        return conversation(&found, id).await;
    }
    if let Some(status) = asked_number(&query, "status") {
        found = found.closed(status != 0);
    }
    let (page, size) = paging(&query);
    Ok(Json(
        json!({ "data": found.page(page, size).await?, "total": found.count().await? }),
    ))
}

pub async fn staff_ticket_reply(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let staff = auth_api::require_staff(&headers, token_in(&body)).await?;
    let ticket = answered_by(&staff).find(id(&body, "id")).await?;
    tickets::answer(ticket.id, staff.user.id, text(&body, "message")).await?;
    Ok(done())
}

pub async fn staff_ticket_close(
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> laravel::Result<Json<Value>> {
    let staff = auth_api::require_staff(&headers, token_in(&body)).await?;
    let ticket = answered_by(&staff).find(id(&body, "id")).await?;
    tickets::close(ticket.id).await?;
    Ok(done())
}

// ── Announcements ──────────────────────────────────────────────────────────

async fn every_notice() -> laravel::Result<Json<Value>> {
    let notices = Notice::query().order_by(Notice::id.desc()).get().await?;
    let rows: Vec<Value> = notices.iter().map(articles::notice_row).collect();
    Ok(Json(json!({ "data": rows })))
}

pub async fn notice_fetch(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, token_in_query(&query)).await?;
    every_notice().await
}

pub async fn staff_notice_fetch(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    let _staff = auth_api::require_staff(&headers, token_in_query(&query)).await?;
    every_notice().await
}

/// Write an announcement or change one. What the form does not send stays as it is; a new one is
/// hidden until the administrator shows it.
pub async fn notice_save(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, token_in(&body)).await?;
    let (title, content) = (text(&body, "title"), text(&body, "content"));
    if title.is_empty() || content.is_empty() {
        return Err(refused("عنوان و متن اعلان الزامی است."));
    }
    let optional = |name: &str| {
        body.get(name)
            .map(|_| Some(text(&body, name).to_owned()).filter(|value| !value.is_empty()))
    };
    let picture = optional("img_url");
    if let Some(Some(address)) = &picture
        && !(address.starts_with("https://") || address.starts_with("http://"))
    {
        return Err(refused("نشانی تصویر معتبر نیست."));
    }
    let tags = body.get("tags").map(|tags| match tags {
        Value::Array(_) => tags.to_string(),
        _ => "[]".to_owned(),
    });
    let show = body.get("show").and_then(val_to_bool);
    let target = optional("target_email");
    let before = match body.get("id").and_then(val_to_u64).filter(|id| *id > 0) {
        Some(id) => Some(Notice::find_or_fail(id).await?),
        None => None,
    };
    let notice = match before {
        Some(mut notice) => {
            let (img_url, tags) = (
                picture.unwrap_or_else(|| notice.img_url.clone()),
                tags.unwrap_or_else(|| notice.tags.clone()),
            );
            let (show, target_email) = (
                show.unwrap_or(notice.show),
                target.unwrap_or_else(|| notice.target_email.clone()),
            );
            update!(notice {
                title,
                content,
                img_url,
                tags: &tags,
                show,
                target_email,
            })
            .await?;
            notice
        }
        None => {
            create!(Notice {
                title,
                content,
                img_url: picture.flatten(),
                tags: tags.as_deref().unwrap_or("[]"),
                show: show.unwrap_or(false),
                target_email: target.flatten(),
            })
            .await?
        }
    };
    Ok(Json(json!({ "data": true, "notice": articles::notice_row(&notice) })))
}

/// Show a hidden one, hide a shown one.
pub async fn notice_show(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, token_in(&body)).await?;
    let mut notice = Notice::find_or_fail(id(&body, "id")).await?;
    let show = body.get("show").and_then(val_to_bool).unwrap_or(!notice.show);
    update!(notice { show }).await?;
    Ok(done())
}

pub async fn notice_drop(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, token_in(&body)).await?;
    let notice = Notice::find_or_fail(id(&body, "id")).await?;
    Notice::query().filter(Notice::id.eq(notice.id)).delete().await?;
    Ok(done())
}

// ── Articles ───────────────────────────────────────────────────────────────

fn article_row(article: &KnowledgeArticle) -> Value {
    json!({
        "id": article.id,
        "language": article.language,
        "category": article.category,
        "title": article.title,
        "body": article.body,
        "sort": article.sort,
        "show": i32::from(article.show),
        "created_at": article.created_at.as_second(),
        "updated_at": article.updated_at.as_second(),
    })
}

/// One article as it is written, or the list without the texts.
pub async fn knowledge_fetch(headers: HeaderMap, UrlQuery(query): UrlQuery<Query>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, token_in_query(&query)).await?;
    if let Some(id) = asked_number(&query, "id") {
        let article = KnowledgeArticle::find_or_fail(id).await?;
        return Ok(Json(json!({ "data": article_row(&article) })));
    }
    let rows: Vec<Value> = KnowledgeArticle::query()
        .order_by(KnowledgeArticle::sort.asc())
        .order_by(KnowledgeArticle::id.asc())
        .get()
        .await?
        .iter()
        .map(|article| {
            json!({
                "id": article.id,
                "title": article.title,
                "category": article.category,
                "language": article.language,
                "show": i32::from(article.show),
                "updated_at": article.updated_at.as_second(),
            })
        })
        .collect();
    Ok(Json(json!({ "data": rows })))
}

pub async fn knowledge_categories(
    headers: HeaderMap,
    UrlQuery(query): UrlQuery<Query>,
) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, token_in_query(&query)).await?;
    let mut names: Vec<String> = Vec::new();
    for article in KnowledgeArticle::query()
        .order_by(KnowledgeArticle::id.asc())
        .get()
        .await?
    {
        if !names.contains(&article.category) {
            names.push(article.category);
        }
    }
    Ok(Json(json!({ "data": names })))
}

/// Write an article or change one. Its place and whether it is shown are not part of the form.
pub async fn knowledge_save(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, token_in(&body)).await?;
    let [category, language, title, content] = ["category", "language", "title", "body"].map(|name| text(&body, name));
    if [category, language, title, content]
        .iter()
        .any(|field| field.is_empty())
    {
        return Err(refused("دسته، زبان، عنوان و متن مقاله الزامی است."));
    }
    let show = body.get("show").and_then(val_to_bool);
    let sort = body.get("sort").and_then(val_to_i64).map(|sort| sort as i32);
    let before = match body.get("id").and_then(val_to_u64).filter(|id| *id > 0) {
        Some(id) => Some(KnowledgeArticle::find_or_fail(id).await?),
        None => None,
    };
    let article = match before {
        Some(mut article) => {
            let (sort, show) = (sort.unwrap_or(article.sort), show.unwrap_or(article.show));
            update!(article {
                category,
                language,
                title,
                body: content,
                sort,
                show,
            })
            .await?;
            article
        }
        None => {
            create!(KnowledgeArticle {
                category,
                language,
                title,
                body: content,
                sort: sort.unwrap_or(0),
                show: show.unwrap_or(false),
            })
            .await?
        }
    };
    Ok(Json(json!({ "data": true, "article": article_row(&article) })))
}

pub async fn knowledge_show(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, token_in(&body)).await?;
    let mut article = KnowledgeArticle::find_or_fail(id(&body, "id")).await?;
    let show = body.get("show").and_then(val_to_bool).unwrap_or(!article.show);
    update!(article { show }).await?;
    Ok(done())
}

/// Put the articles in the order given. That is no change to them: their dates stay.
pub async fn knowledge_sort(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, token_in(&body)).await?;
    let ids: Vec<u64> = body
        .get("knowledge_ids")
        .and_then(Value::as_array)
        .ok_or_else(|| refused("فهرست مقاله‌ها الزامی است."))?
        .iter()
        .filter_map(val_to_u64)
        .collect();
    db::transaction(async |_| {
        for (place, id) in (1_i32..).zip(&ids) {
            db::query!("UPDATE knowledge_articles SET sort = {place} WHERE id = {id}")
                .update()
                .await?;
        }
        Ok(())
    })
    .await?;
    Ok(done())
}

pub async fn knowledge_drop(headers: HeaderMap, axum::Json(body): axum::Json<Value>) -> laravel::Result<Json<Value>> {
    let _admin = auth_api::require_admin(&headers, token_in(&body)).await?;
    let article = KnowledgeArticle::find_or_fail(id(&body, "id")).await?;
    KnowledgeArticle::query()
        .filter(KnowledgeArticle::id.eq(article.id))
        .delete()
        .await?;
    Ok(done())
}
