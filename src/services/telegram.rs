//! Messages to Telegram that somebody caused and nobody waits for. They go through the queue, as in
//! PHP Irboard: a customer's order does not hang because Telegram cannot be reached.

use crate::{
    jobs::SendTelegramJob,
    services::{platform, settings},
};
use laravel::http::client;
use serde_json::{Value, json};

/// The longest text Telegram takes, in the units it counts in.
const LONGEST: usize = 4096;

/// Tell one chat something.
pub async fn tell(chat: i64, text: &str) -> laravel::Result<()> {
    let text = shortened(text, LONGEST);
    SendTelegramJob { chat, text }.dispatch().await?;
    Ok(())
}

/// Tell every administrator who has connected the bot. Returns how many.
pub async fn tell_admins(text: &str) -> laravel::Result<usize> {
    tell_all(text, false).await
}

/// Tell the first administrator, or every one when the bot's settings say so.
pub async fn tell_admins_by_switch(text: &str) -> laravel::Result<usize> {
    tell_all(text, true).await
}

async fn tell_all(text: &str, by_switch: bool) -> laravel::Result<usize> {
    if !settings::get_bool("telegram_bot_enable", false).await? {
        return Ok(0);
    }
    let chats = platform::admin_telegram_targets(by_switch, false).await?;
    for chat in &chats {
        tell(*chat, text).await?;
    }
    Ok(chats.len())
}

/// Hand a message to Telegram. An error means that it is worth another try: Telegram could not be
/// reached or asks to wait. What it refuses, because the customer has blocked the bot for example,
/// it would refuse again.
pub async fn deliver(chat: i64, text: &str) -> laravel::Result<()> {
    let token = settings::get_or("telegram_bot_token", "").await?;
    let token = token.trim();
    if token.is_empty() {
        return Ok(());
    }
    let answer = client::post(format!("https://api.telegram.org/bot{token}/sendMessage"))
        .json(json!({ "chat_id": chat, "text": text, "disable_web_page_preview": true }))
        .accept_json()
        .await
        // The address in the error's text has the token in it.
        .map_err(|_| laravel::Error::msg("Telegram cannot be reached"))?;
    let status = answer.status().as_u16();
    if status == 429 || status >= 500 {
        return Err(laravel::Error::msg(format!("Telegram answered {status}")));
    }
    if !answer.successful() {
        let said: Value = answer.json().unwrap_or_default();
        tracing::info!(target: "irboard::telegram", chat, status, why = said["description"].as_str(), "refused");
    }
    Ok(())
}

/// The beginning of a text, in at most so many UTF-16 units.
pub fn shortened(text: &str, longest: usize) -> String {
    if text.encode_utf16().count() <= longest {
        return text.to_owned();
    }
    let mut length = 0;
    let mut short: String = text
        .chars()
        .take_while(|letter| {
            length += letter.len_utf16();
            length < longest
        })
        .collect();
    short.push('…');
    short
}

#[cfg(test)]
mod tests {
    use super::shortened;

    #[test]
    fn a_long_text_is_cut_where_telegram_would_refuse_it() {
        assert_eq!(shortened("سلام", 4), "سلام");
        assert_eq!(shortened("سلام!", 4), "سلا…");
        // A face counts as two and is not cut in half.
        assert_eq!(shortened("😀😀😀", 6), "😀😀😀");
        assert_eq!(shortened("😀😀😀", 5), "😀😀…");
        assert_eq!(shortened("😀😀😀", 4), "😀…");
    }
}
