/// Render themed RTL responsive HTML emails for Irboard (`default` and `classic` templates).
pub fn render(template: &str, theme: &str, app_name: &str, app_url: &str, subject: &str, body: &str) -> String {
    let safe_app = html_escape(if app_name.trim().is_empty() {
        "Irboard"
    } else {
        app_name.trim()
    });
    let safe_subject = html_escape(subject);
    let safe_body = html_escape(body).replace('\n', "<br>");
    let safe_url = html_escape(app_url.trim());

    let (accent, badge_label) = match template.trim().to_ascii_lowercase().as_str() {
        "verify" => ("#2563eb", "کد تأیید ایمیل"),
        "remind_expire" | "remind" => ("#d97706", "یادآوری انقضای اشتراک"),
        "remind_traffic" => ("#ea580c", "یادآوری مصرف ترافیک"),
        "auto_renewal_success" => ("#059669", "تمدید خودکار موفق"),
        "auto_renewal_failed" => ("#dc2626", "عدم موفقیت تمدید خودکار"),
        "mail_login" | "quick_login" => ("#4f46e5", "ورود سریع به حساب"),
        _ => ("#0f766e", "اطلاع‌رسانی"),
    };

    let button_html = if safe_url.starts_with("https://") || safe_url.starts_with("http://") {
        format!(
            r#"<div style="margin-top:24px;text-align:center;">
  <a href="{safe_url}" style="display:inline-block;padding:12px 28px;border-radius:8px;background:{accent};color:#ffffff;text-decoration:none;font-size:14px;font-weight:600;">ورود به پنل کاربری</a>
</div>"#
        )
    } else {
        String::new()
    };

    if theme.trim().eq_ignore_ascii_case("classic") {
        return format!(
            r#"<!DOCTYPE html>
<html lang="fa" dir="rtl">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>{safe_subject}</title>
</head>
<body style="margin:0;padding:24px;background:#f4f4f5;font-family:Tahoma,Arial,sans-serif;color:#18181b;direction:rtl;">
  <table role="presentation" width="100%" cellspacing="0" cellpadding="0" style="max-width:580px;margin:0 auto;background:#ffffff;border:1px solid #e4e4e7;border-radius:6px;">
    <tr>
      <td style="padding:20px 24px;border-bottom:2px solid {accent};">
        <div style="font-size:18px;font-weight:700;color:#18181b;">{safe_app}</div>
        <div style="font-size:12px;color:#71717a;margin-top:4px;">{badge_label}</div>
      </td>
    </tr>
    <tr>
      <td style="padding:24px;font-size:14px;line-height:1.85;color:#27272a;">
        <h2 style="margin:0 0 12px;font-size:16px;color:#18181b;">{safe_subject}</h2>
        <div>{safe_body}</div>
        {button_html}
      </td>
    </tr>
    <tr>
      <td style="padding:14px 24px;background:#fafafa;border-top:1px solid #e4e4e7;font-size:11px;color:#71717a;text-align:center;">
        این ایمیل به‌صورت خودکار توسط {safe_app} ارسال شده است.
      </td>
    </tr>
  </table>
</body>
</html>"#
        );
    }

    // Default modern card theme
    format!(
        r#"<!DOCTYPE html>
<html lang="fa" dir="rtl">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>{safe_subject}</title>
</head>
<body style="margin:0;padding:28px 16px;background:#0f172a;font-family:Vazirmatn,Tahoma,Arial,sans-serif;color:#0f172a;direction:rtl;">
  <table role="presentation" width="100%" cellspacing="0" cellpadding="0" style="max-width:600px;margin:0 auto;background:#ffffff;border-radius:14px;overflow:hidden;box-shadow:0 10px 30px rgba(15,23,42,0.25);">
    <tr>
      <td style="padding:24px 28px;background:{accent};color:#ffffff;">
        <div style="font-size:20px;font-weight:700;letter-spacing:-0.01em;">{safe_app}</div>
        <div style="display:inline-block;margin-top:8px;padding:3px 10px;border-radius:999px;background:rgba(255,255,255,0.2);font-size:12px;">{badge_label}</div>
      </td>
    </tr>
    <tr>
      <td style="padding:28px;font-size:14px;line-height:1.9;color:#334155;">
        <h1 style="margin:0 0 14px;font-size:17px;color:#0f172a;">{safe_subject}</h1>
        <div style="background:#f8fafc;border:1px solid #e2e8f0;border-radius:10px;padding:18px 20px;color:#1e293b;">{safe_body}</div>
        {button_html}
      </td>
    </tr>
    <tr>
      <td style="padding:16px 28px;background:#f8fafc;border-top:1px solid #e2e8f0;font-size:12px;color:#64748b;text-align:center;">
        ارسال‌شده از سامانهٔ {safe_app} — لطفاً به این ایمیل پاسخ ندهید.
      </td>
    </tr>
  </table>
</body>
</html>"#
    )
}

fn html_escape(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
