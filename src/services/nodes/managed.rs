//! Nodes of mihomo's kinds that V2bX serves to every customer with credentials of their own (PHP Irboard:
//! Mihomo/ManagedServer.php).

use crate::{
    models::ServerRoute,
    services::profiles::{
        php::{self, Row},
        registry, sudoku,
    },
};
use serde_json::{Value, json};

/// What is wrong with a node's settings: the field, and PHP's text about it for the administrator.
pub type Problem = (&'static str, String);

/// What V2bX puts in place of this is the customer's UUID.
const OWN: &str = "{{uuid}}";

/// The settings that say who a customer is. Snell's key is the password of its ShadowTLS too; Sudoku's customers have
/// a part of the node's key, which V2bX works out for each.
fn credentials(kind: &str) -> &'static [&'static str] {
    match kind {
        "sudoku" => &[],
        "snell" => &["psk"],
        _ => &["username", "password"],
    }
}

/// Whether V2bX can serve the node like this. A node that leads to another one has no listener and is not asked about.
pub fn check(kind: &str, settings: &Row) -> Result<(), Problem> {
    let options = registry::get(kind)
        .map(|protocol| protocol.options(settings))
        .unwrap_or_default();
    if kind == "sudoku" {
        return match sudoku::problem(options.get("key").and_then(Value::as_str).unwrap_or_default()) {
            Some(problem) => Err(("key", problem.to_owned())),
            None => Ok(()),
        };
    }
    if kind == "snell" {
        check_shadow_tls(options.get("obfs-opts"))?;
    }
    let mut templates = String::new();
    for field in credentials(kind) {
        let template = php::text_of(&options, &[field]);
        let rest = template.replace(OWN, "").replace("{{user_id}}", "");
        if rest.contains("{{") {
            return Err((field, "قالب مشخصات معتبر نیست.".into()));
        }
        if rest.len() == template.len() && !template.is_empty() {
            return Err((
                field,
                "در حالت V2bX، مشخصات باید برای هر کاربر یکتا باشند؛ از {{uuid}} استفاده کنید یا فیلد را خالی بگذارید."
                    .into(),
            ));
        }
        templates.push_str(if template.is_empty() { OWN } else { &template });
    }
    // The number of an account is no secret: with nothing else, everybody could use and bill any of them.
    if !templates.contains(OWN) {
        return Err((
            if kind == "snell" { "psk" } else { "password" },
            "شناسهٔ عددی کاربر قابل حدس است؛ نام کاربری یا رمز عبور باید {{uuid}} داشته باشد یا خالی بماند.".into(),
        ));
    }
    if kind == "mieru" && php::filled(options.get("port-range")).is_some() {
        return Err(("port_range", "نود مدیریت‌شده از یک پورت سرویس استفاده می‌کند.".into()));
    }
    Ok(())
}

/// Snell itself does not know its customers. V2bX tells them apart by the password of ShadowTLS.
fn check_shadow_tls(options: Option<&Value>) -> Result<(), Problem> {
    let options = options.and_then(Value::as_object);
    let usable = options.is_some_and(|options| {
        options.get("mode").is_some_and(|mode| mode == "shadow-tls")
            && options.get("version").map(php::int) == Some(3)
            && !php::text_of(options, &["host"]).trim().is_empty()
    });
    if !usable {
        return Err((
            "obfs_opts",
            r#"Snell مدیریت‌شده کاربران را با ShadowTLS نسخهٔ ۳ از هم جدا می‌کند؛ mode را shadow-tls، version را 3 و host را دامنهٔ یک سایت TLS 1.3 بگذارید، مثلاً {"mode":"shadow-tls","version":3,"host":"www.example.com"}"#.into(),
        ));
    }
    if options.is_some_and(|options| options.contains_key("password")) {
        return Err((
            "obfs_opts",
            "رمز ShadowTLS هر کاربر همان کلید PSK اوست؛ password را از obfs-opts حذف کنید.".into(),
        ));
    }
    Ok(())
}

/// V2bX refuses a node of mihomo's kinds with a route that does more than block.
pub async fn check_routes(ids: &[u64]) -> laravel::Result<Result<(), Problem>> {
    let mut others = Vec::new();
    for id in ids {
        if let Some(route) = ServerRoute::find(*id).await?
            && !matches!(route.action.as_str(), "block" | "block_ip" | "block_port" | "protocol")
        {
            others.push(route.remarks);
        }
    }
    Ok(if others.is_empty() {
        Ok(())
    } else {
        Err((
            "route_id",
            format!(
                "هستهٔ Mihomo در V2bX فقط مسیرهای مسدودسازی (block، block_ip، block_port و protocol) را اجرا می‌کند و نودی با مسیر DNS یا خروجی را بالا نمی‌آورد؛ این مسیرها را از نود بردارید: {}",
                others.join("، ")
            ),
        ))
    })
}

/// What V2bX gets for the node. Nothing of the settings that are the customers' alone goes with it, such as their
/// certificate or the proxy they go through.
pub fn config(kind: &str, host: &str, settings: &Row) -> Result<Value, Problem> {
    check(kind, settings)?;
    let mut options = registry::get(kind)
        .map(|protocol| protocol.options(settings))
        .unwrap_or_default();
    options.retain(|_, value| value != "");
    let template = |names: &[&str]| {
        php::filled(php::first(&options, names))
            .cloned()
            .unwrap_or_else(|| OWN.into())
    };
    let mut config = json!({
        "host": host,
        "username": template(&["username"]),
        "password": template(&["password", "psk"]),
    });
    let sent: &[&str] = match kind {
        "mieru" => &["transport", "traffic-pattern"],
        "shadowquic" => &[
            "alpn",
            "quic-versions",
            "zero-rtt",
            "congestion-controller",
            "up",
            "down",
            "cwnd",
            "bbr-profile",
            "recv-window-conn",
            "recv-window",
            "disable-mtu-discovery",
            "max-datagram-frame-size",
        ],
        "sudoku" => &[
            "key",
            "aead-method",
            "padding-min",
            "padding-max",
            "table-type",
            "enable-pure-downlink",
            "custom-table",
            "custom-tables",
            "http-mask",
            "http-mask-mode",
            "path-root",
        ],
        "snell" => &["version"],
        _ => &["tls"],
    };
    for option in sent {
        if let Some(value) = options.get(*option) {
            config[option.replace('-', "_")] = value.clone();
        }
    }
    match kind {
        "sudoku" => {
            // Sudoku's clients read the nested form too, and it goes before the other.
            if let Some(Value::Object(mask)) = options.get("httpmask") {
                if let Some(disabled) = mask.get("disable") {
                    config["http_mask"] = (!php::truthy(disabled)).into();
                }
                for (option, field) in [("mode", "http_mask_mode"), ("path-root", "path_root")] {
                    if let Some(value) = php::filled(mask.get(option)) {
                        config[field] = value.clone();
                    }
                }
            }
        }
        "snell" => {
            let obfs = &options["obfs-opts"];
            config["obfs_opts"] = json!({
                "mode": obfs["mode"], "host": obfs["host"], "version": php::int(&obfs["version"]),
            });
        }
        // ShadowQUIC sends whoever does not know a password to this site.
        "http" | "socks5" | "shadowquic" => {
            config["server_name"] = php::filled(options.get("sni")).cloned().unwrap_or_else(|| host.into());
        }
        _ => {}
    }
    Ok(config)
}
