use serde_json::{Value, json};

pub fn render(data: &Value) -> String {
    let title = data["app_name"].as_str().unwrap_or("Irboard");
    let settings = json!({
        "title":title,"assets_path":"/theme/default/assets",
        "theme":{"sidebar":"light","header":"dark","color":"default"},
        "version":env!("CARGO_PKG_VERSION"),"background_url":"",
        "description":data["app_description"].as_str().unwrap_or(""),
        "i18n":["zh-CN","en-US","ja-JP","vi-VN","ko-KR","zh-TW","fa-IR"],
        "logo":data["logo"].as_str().unwrap_or("")
    });
    let script = settings.to_string().replace('<', "\\u003c");
    let title = title
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let mut page = format!(
        r#"<!DOCTYPE html><html><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>{title}</title>
<link rel="stylesheet" href="/theme/default/assets/components.chunk.css">
<link rel="stylesheet" href="/theme/default/assets/umi.css">
<script>window.routerBase="/";window.settings={script};
if(navigator.language.split('-')[0]==='fa' && !localStorage.getItem('umi_locale')){{
  localStorage.setItem('umi_locale','fa-IR');
}}
</script>"#
    );
    for lang in [
        "zh-CN", "zh-TW", "en-US", "ja-JP", "vi-VN", "ko-KR", "fa-IR",
    ] {
        page.push_str(&format!(
            r#"<script src="/theme/default/assets/i18n/{lang}.js"></script>"#
        ));
    }
    page.push_str(
        r#"</head><body><div id="root"></div>
<script src="/theme/default/assets/vendors.async.js"></script>
<script src="/theme/default/assets/components.async.js"></script>
<script src="/theme/default/assets/umi.js"></script></body></html>"#,
    );
    page
}

#[test]
fn escapes_script_end() {
    let page =
        render(&json!({"app_name":"</title><script>alert(1)","logo":"</script><script>alert(2)"}));
    assert!(!page.contains("<script>alert"));
}
