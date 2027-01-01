//! What a customer's subscription link answers (PHP Irboard: ClientController.php, AppController.php and the
//! middleware Client.php).

use super::{Account, Answer, Client, Site, clash, groups, outbound::Customer, php::Row, servers, template, yaml};
use crate::{
    models::{AccessKey, PlanExtra, Subscription, UserProfile},
    services::{calendar, commerce, settings, subscription_links},
};
use laravel::http::Response;
use serde_json::json;

/// The profile for a client app, told by the link's `flag` or the app's own name.
pub async fn subscription(token: &str, flag: Option<&str>, agent: Option<&str>) -> laravel::Result<Response> {
    let key = match holder(token).await? {
        Ok(key) => key,
        Err(refusal) => return Ok(refusal),
    };
    let Some((account, sub)) = available(&key).await? else {
        return Ok(Response::new("اشتراک شما منقضی شده یا غیرفعال است.")
            .with_status(403)
            .with_header("Content-Type", "text/plain; charset=utf-8")
            .with_header("Cache-Control", "private, no-store"));
    };
    let flag = flag.filter(|flag| !flag.is_empty()).or(agent).unwrap_or_default();
    let Some(client) = Client::of(flag) else {
        return crate::services::protocols::render_subscription(&key.token, Some(flag), agent).await;
    };
    let mut nodes = servers::of_customer(account.customer(), &sub).await?;
    if settings::get_bool("show_info_to_server_enable", false).await? {
        nodes = servers::with_lines(nodes, &lines(&account, &sub).await?);
    }
    let site = site().await?;
    let Answer { headers, body } = super::answer(client, &account, &nodes, &site)?;
    let response = Response::new(body)
        .with_header("Content-Type", "text/yaml; charset=utf-8")
        .with_header("Cache-Control", "private, no-store");
    Ok(headers
        .into_iter()
        .fold(response, |response, (name, value)| response.with_header(name, value)))
}

/// Whose link it is, or what the middleware says to a wrong one.
async fn holder(token: &str) -> laravel::Result<Result<AccessKey, Response>> {
    if token.is_empty() {
        return Ok(Err(refused("token is null")));
    }
    let token = match subscription_links::resolve(token).await {
        Err(error) if error.status() == 403 => return Ok(Err(refused("token is error"))),
        token => token?,
    };
    let key = AccessKey::first_where(AccessKey::token.eq(token)).await?;
    Ok(key.ok_or_else(|| refused("token is error")))
}

fn refused(why: &'static str) -> Response {
    Response::new(json!({ "message": why }).to_string())
        .with_status(403)
        .with_header("Content-Type", "application/json")
        .with_header("Cache-Control", "private, no-store")
}

/// The customer, unless they are banned, have no package or are past its end. Used-up traffic does not stop a
/// profile: it is the nodes that let such a customer wait.
async fn available(key: &AccessKey) -> laravel::Result<Option<(Account, Subscription)>> {
    let is_banned = UserProfile::first_where(UserProfile::user_id.eq(key.user_id))
        .await?
        .is_some_and(|profile| profile.banned);
    let sub = Subscription::first_where(Subscription::user_id.eq(key.user_id)).await?;
    let now = laravel::now().timestamp().as_second();
    let sub = sub.filter(|sub| !is_banned && sub.quota_bytes != 0 && (sub.expires == 0 || sub.expires > now));
    Ok(sub.map(|sub| {
        let account = Account {
            id: key.user_id,
            uuid: key.uuid.clone(),
            token: key.token.clone(),
            uploaded: sub.uploaded,
            downloaded: (sub.used_bytes - sub.uploaded).max(0),
            quota: sub.quota_bytes,
            expires: Some(sub.expires).filter(|at| *at != 0),
        };
        (account, sub)
    }))
}

/// What is left of the package, for the nodes in front of the list that only tell it.
async fn lines(account: &Account, sub: &Subscription) -> laravel::Result<Vec<String>> {
    let left = account.quota - account.uploaded - account.downloaded;
    let mut lines = vec![format!("ترافیک：{}", servers::traffic(left))];
    let own = PlanExtra::first_where(PlanExtra::plan_id.eq(sub.plan_id))
        .await?
        .and_then(|plan| plan.reset_traffic_method);
    let method = match own {
        Some(method) => method,
        None => settings::get_i64("reset_traffic_method", 0).await? as i32,
    };
    let now = laravel::now().timestamp().as_second();
    if let Some(days) = commerce::reset_days(now, sub.expires, method).filter(|days| *days != 0) {
        lines.push(format!("روزهای باقی‌مانده تا بازنشانی بعدی：{days}"));
    }
    let ends = account.expires.map(|at| calendar::jalali(at).replace('/', "-"));
    lines.push(format!("تاریخ：{}", ends.unwrap_or_else(|| "نامعلوم".to_owned())));
    Ok(lines)
}

/// The configuration of the panel's own app: its template with the nodes the Clash of old knows in every group. A
/// customer without a valid package gets it without nodes.
pub async fn app_config(token: &str) -> laravel::Result<Response> {
    let key = match holder(token).await? {
        Ok(key) => key,
        Err(refusal) => return Ok(refusal),
    };
    let nodes: Vec<Row> = match available(&key).await? {
        Some((account, sub)) => servers::of_customer(account.customer(), &sub).await?,
        None => Vec::new(),
    };
    let site = site().await?;
    let template = template::app(&site.rules)?;
    let proxies = clash::proxies(&template.config, &nodes, &site.name, |node| {
        clash::plain(node, &key.uuid)
    });
    let config = groups::fill_all(template.config.clone(), proxies);
    Ok(Response::new(yaml::dump(&config)).with_header("Content-Type", "text/yaml"))
}

async fn site() -> laravel::Result<Site> {
    Ok(Site {
        name: settings::get_or("app_name", "Irboard").await?,
        url: settings::get_or("app_url", &laravel::config().app.url).await?,
        rules: template::directory(),
    })
}

impl Account {
    fn customer(&self) -> Customer<'_> {
        Customer {
            id: self.id,
            uuid: &self.uuid,
        }
    }
}
