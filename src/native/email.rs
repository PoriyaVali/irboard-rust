use super::*;
use aws_lc_rs::hmac;
use std::{
    collections::HashMap,
    io::Write,
    process::{Command, Stdio},
};

const FAILED: Error = Error(503, "ارسال ایمیل در دسترس نیست");
const BAD_CODE: Error = Error(422, "کد نادرست یا منقضی است");
struct Code {
    issued: Instant,
    tag: hmac::Tag,
    attempts: u8,
}
pub(super) struct Policy {
    allowed: Option<Vec<String>>,
    pub verify: bool,
    pub invite: bool,
    captcha: bool,
    secret: hmac::Key,
    codes: Mutex<HashMap<(String, bool), Code>>,
}
impl Policy {
    pub fn new(guest: &V, register: bool) -> std::result::Result<Self, Box<dyn std::error::Error>> {
        let verify = guest["is_email_verify"] == 1;
        let captcha = guest["is_recaptcha"] == 1;
        if register && verify && env::var_os("IRBOARD_SENDMAIL").is_none() {
            return Err("email verification needs IRBOARD_SENDMAIL".into());
        }
        if register
            && captcha
            && (env::var("IRBOARD_RECAPTCHA_SECRET")
                .unwrap_or_default()
                .is_empty()
                || field(guest, "recaptcha_site_key").is_err())
        {
            return Err("reCAPTCHA requires site key and IRBOARD_RECAPTCHA_SECRET".into());
        }
        let allowed = guest["email_whitelist_suffix"].as_array().map(|arr| {
            arr.iter()
                .filter_map(|s| s.as_str().map(|v| v.trim().to_lowercase()))
                .collect()
        });
        let mut random = [0; 32];
        aws_lc_rs::rand::fill(&mut random).map_err(|_| "random generation failed")?;
        Ok(Self {
            allowed,
            verify,
            captcha,
            invite: guest["is_invite_force"] == 1,
            secret: hmac::Key::new(hmac::HMAC_SHA256, &random),
            codes: Default::default(),
        })
    }
    pub fn address(&self, p: &V, registration: bool) -> Result<String> {
        let email = field(p, "email")?.trim().to_ascii_lowercase();
        let (local, domain) = email.split_once('@').ok_or(INVALID)?;
        if email.len() > 254
            || local.is_empty()
            || local.len() > 64
            || local.starts_with('-')
            || !local
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
            || !domain.contains('.')
            || !domain.split('.').all(|label| {
                !label.is_empty()
                    && label
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
        {
            return Err(INVALID);
        }
        if registration
            && self
                .allowed
                .as_ref()
                .is_some_and(|domains| !domains.iter().any(|d| d == domain))
        {
            return Err(Error(422, "دامنه ایمیل پذیرفته نیست"));
        }
        Ok(email)
    }
    pub fn challenge(&self, p: &V) -> Result<()> {
        if !self.captcha {
            return Ok(());
        }
        let token = field(p, "recaptcha_data")?;
        let secret = env::var("IRBOARD_RECAPTCHA_SECRET").map_err(|_| DENIED)?;
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(8)))
            .build()
            .into();
        let v: V = agent
            .post("https://www.google.com/recaptcha/api/siteverify")
            .send_form([("secret", secret.as_str()), ("response", token)])
            .map_err(|_| DENIED)?
            .body_mut()
            .with_config()
            .limit(32768)
            .read_json()
            .map_err(|_| DENIED)?;
        if v["success"] != true {
            return Err(DENIED);
        }
        Ok(())
    }
    pub fn consume(&self, p: &V, recovery: bool) -> Result<String> {
        let address = self.address(p, !recovery)?;
        let code = field(p, "email_code").map_err(|_| BAD_CODE)?;
        let mut codes = self.codes.lock().map_err(|_| INTERNAL)?;
        let k = (address.clone(), recovery);
        let item = codes.get_mut(&k).ok_or(BAD_CODE)?;
        if item.issued.elapsed() >= Duration::from_secs(300) || item.attempts >= 3 {
            codes.remove(&k);
            return Err(BAD_CODE);
        }
        item.attempts += 1;
        if hmac::verify(&self.secret, code.as_bytes(), item.tag.as_ref()).is_err() {
            return Err(BAD_CODE);
        }
        codes.remove(&k);
        Ok(address)
    }
}
pub(super) fn issue(store: &Store, p: &V) -> Result<Response> {
    let path = env::var_os("IRBOARD_SENDMAIL").ok_or(FAILED)?;
    let recovery = p["isforget"] == true || number(p, "isforget").unwrap_or(0) == 1;
    if !recovery && (!store.register || !store.policy.verify) {
        return Err(DENIED);
    }
    let address = store.policy.address(p, !recovery)?;
    store.policy.challenge(p)?;
    let exists: bool = {
        let db = store.db.lock().map_err(|_| INTERNAL)?;
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM users WHERE email=?)",
            [&address],
            |r| r.get(0),
        )?
    };
    let key = (address.clone(), recovery);
    let mut random = [0; 8];
    aws_lc_rs::rand::fill(&mut random).map_err(|_| INTERNAL)?;
    let code = format!("{:06}", u64::from_le_bytes(random) % 1000000);
    let policy = &store.policy;
    let issued = Instant::now();
    {
        let mut codes = policy.codes.lock().map_err(|_| INTERNAL)?;
        codes.retain(|_, item| item.issued.elapsed() < Duration::from_secs(300));
        if codes
            .get(&key)
            .is_some_and(|v| v.issued.elapsed() < Duration::from_secs(60))
        {
            return Err(Error(429, "یک دقیقه بعد تلاش کنید"));
        }
        codes.insert(
            key.clone(),
            Code {
                issued,
                tag: hmac::sign(&policy.secret, code.as_bytes()),
                attempts: if exists == recovery { 0 } else { 3 },
            },
        );
    }
    if exists == recovery {
        let purpose = if recovery {
            "بازیابی رمز عبور"
        } else {
            "ثبت‌نام"
        };
        let body = format!(
            "To: {address}\nSubject: Irboard verification\nContent-Type: text/plain; charset=utf-8\n\nکد {purpose} ایربورد\n{code}\nاعتبار تا پنج دقیقه.\n"
        );
        if !deliver(path, &body) {
            policy.codes.lock().map_err(|_| INTERNAL)?.remove(&key);
            return Err(FAILED);
        }
    }
    Ok(Json(data(json!(true))).into_response())
}
fn deliver(path: std::ffi::OsString, body: &str) -> bool {
    let Ok(mut child) = Command::new(path)
        .args(["-t", "-i"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let sent = child
        .stdin
        .take()
        .is_some_and(|mut input| input.write_all(body.as_bytes()).is_ok());
    for _ in 0..200 {
        match child.try_wait() {
            Ok(Some(status)) => return sent && status.success(),
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    false
}
pub(super) fn reset(db: &Db, policy: &Policy, p: &V) -> Result<V> {
    let pass = account::password(p, "password")?;
    let email = policy.consume(p, true)?;
    let id: i64 = db.query_row("SELECT id FROM users WHERE email=?", [email], |r| r.get(0))?;
    let hash = bcrypt::hash(pass, 12).map_err(|_| INTERNAL)?;
    db.execute("UPDATE users SET password=? WHERE id=?", params![hash, id])?;
    db.execute("DELETE FROM sessions WHERE user_id=?", [id])?;
    telegram::revoke(db, id)?;
    Ok(data(json!(true)))
}
