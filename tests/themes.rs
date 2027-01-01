//! The looks of the customers' page: what the administrator's dialog offers is what the page uses.

use app::{
    models::{Administrator, User},
    services::{auth_api, settings},
};
use axum::http::HeaderMap;
use base64::prelude::{BASE64_STANDARD, Engine as _};
use laravel::{model::create, testing::prelude::*};
use serde_json::json;

#[laravel::test]
async fn a_theme_is_set_by_what_its_dialog_offers(app: Application) -> laravel::Result<()> {
    let admin = User::factory().create().await?;
    create!(Administrator { user_id: admin.id }).await?;
    let jwt = auth_api::issue_session(&admin, &HeaderMap::new()).await?.0;

    let themes = app
        .get("/api/v1/admin/theme/getThemes")
        .header("Authorization", &jwt)
        .await
        .json();
    for (name, theme) in themes["data"]["themes"].as_object().unwrap() {
        for field in theme["configs"].as_array().unwrap() {
            // The dialog goes through the options of every list: without them it stays white.
            let offers = field["select_options"]
                .as_object()
                .is_some_and(|options| options.contains_key(field["default_value"].as_str().unwrap_or_default()));
            assert!(field["field_type"] != "select" || offers, "{name}: {field}");
        }
    }
    let ask = async |path: &str, body: serde_json::Value| {
        app.post(format!("/api/v1/admin/theme/{path}"))
            .header("Authorization", &jwt)
            .json(body)
            .await
    };
    let untouched = ask("getThemeConfig", json!({ "name": "default" })).await.json();
    assert_eq!(untouched["data"]["theme_header"], "dark");
    assert_eq!(untouched["data"]["custom_html"], "");

    let wanted = json!({
        "theme_color": "green", "theme_sidebar": "dark", "theme_header": "light",
        "custom_html": "<i>سلام</i>", "stranger": "1",
    });
    let saved = ask(
        "saveThemeConfig",
        json!({ "name": "default", "config": BASE64_STANDARD.encode(wanted.to_string()) }),
    )
    .await;
    saved.assert_ok();
    let saved = saved.json()["data"].clone();
    assert!(saved.get("stranger").is_none());
    assert_eq!(saved["background_url"], "");
    assert_eq!(
        ask("getThemeConfig", json!({ "name": "default" })).await.json()["data"],
        saved
    );
    let page = app.get("/").await.text();
    for shown in [
        r#""color":"green""#,
        r#""sidebar":"dark""#,
        r#""header":"light""#,
        "<i>سلام</i>",
        "#319795",
    ] {
        assert!(page.contains(shown), "{shown}");
    }

    for nobody in ["../../config", "", "nothing"] {
        ask("getThemeConfig", json!({ "name": nobody }))
            .await
            .assert_status(422);
        ask("saveThemeConfig", json!({ "name": nobody, "config": {} }))
            .await
            .assert_status(422);
    }
    // A theme whose folder is gone must not leave the customers without a page.
    settings::set("frontend_theme", "gone").await?;
    assert!(app.get("/").await.text().contains("/theme/default/assets/umi.js"));
    Ok(())
}
