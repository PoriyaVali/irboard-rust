use base64::prelude::{BASE64_STANDARD, Engine as _};
use laravel::time::Timestamp;
use rustls::{ClientConfig, RootCertStore};
use rustls_pki_types::ServerName;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const IO_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_LINE_BYTES: usize = 8192;

#[derive(Debug, Clone)]
pub struct SmtpConfig {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub encryption: String,
    pub from_address: String,
    pub from_name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Encryption {
    ImplicitTls,
    StartTls,
    Plain,
}

impl SmtpConfig {
    fn mode(&self) -> Encryption {
        match self.encryption.trim().to_ascii_lowercase().as_str() {
            "ssl" | "smtps" => Encryption::ImplicitTls,
            "tls" | "starttls" => Encryption::StartTls,
            "none" | "plain" => Encryption::Plain,
            "" if self.port == 465 => Encryption::ImplicitTls,
            "" if self.port == 587 => Encryption::StartTls,
            _ => Encryption::Plain,
        }
    }
}

fn reject_header_injection(value: &str, field: &str) -> Result<(), String> {
    if value.contains('\r') || value.contains('\n') || value.contains('\0') {
        return Err(format!("smtp: invalid control characters in {field}"));
    }
    Ok(())
}

fn encode_header_utf8(value: &str) -> String {
    if value.is_ascii() {
        value.to_owned()
    } else {
        format!("=?UTF-8?B?{}?=", BASE64_STANDARD.encode(value.as_bytes()))
    }
}

fn wrap_base64(raw: &[u8]) -> String {
    let encoded = BASE64_STANDARD.encode(raw);
    let mut out = String::with_capacity(encoded.len() + (encoded.len() / 76) * 2 + 2);
    for chunk in encoded.as_bytes().chunks(76) {
        if let Ok(s) = std::str::from_utf8(chunk) {
            out.push_str(s);
            out.push_str("\r\n");
        }
    }
    out
}

fn build_tls_connector() -> Result<TlsConnector, String> {
    let mut roots = RootCertStore::empty();
    let loaded = rustls_native_certs::load_native_certs();
    for cert in loaded.certs {
        let _ = roots.add(cert);
    }
    if roots.is_empty() {
        let err_detail = loaded
            .errors
            .first()
            .map(ToString::to_string)
            .unwrap_or_else(|| "no system CA certificates found".to_owned());
        return Err(format!("smtp: failed to load TLS root certificates: {err_detail}"));
    }
    let config = ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("smtp: failed to configure TLS versions: {e}"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(TlsConnector::from(Arc::new(config)))
}

async fn read_response<S: AsyncRead + Unpin>(reader: &mut BufReader<S>) -> Result<(u16, String), String> {
    let mut full = String::new();
    loop {
        let mut line = String::new();
        let bytes = timeout(IO_TIMEOUT, reader.read_line(&mut line))
            .await
            .map_err(|_| "smtp: read timed out".to_owned())?
            .map_err(|e| format!("smtp: read error: {e}"))?;
        if bytes == 0 {
            return Err("smtp: unexpected EOF from server".to_owned());
        }
        if bytes > MAX_LINE_BYTES {
            return Err("smtp: response line exceeded limit".to_owned());
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.len() < 3 || !trimmed.as_bytes()[..3].iter().all(u8::is_ascii_digit) {
            return Err(format!("smtp: malformed response: {trimmed}"));
        }
        let code = trimmed[..3]
            .parse::<u16>()
            .map_err(|_| format!("smtp: malformed status code: {trimmed}"))?;
        if !full.is_empty() {
            full.push('\n');
        }
        full.push_str(trimmed);
        // Multi-line SMTP responses have '-' at index 3; final line has ' ' or ends.
        let sep = trimmed.as_bytes().get(3).copied();
        if sep != Some(b'-') {
            return Ok((code, full));
        }
    }
}

async fn write_command<S: AsyncWrite + Unpin>(writer: &mut S, cmd: &str) -> Result<(), String> {
    timeout(IO_TIMEOUT, async {
        writer.write_all(cmd.as_bytes()).await?;
        writer.write_all(b"\r\n").await?;
        writer.flush().await
    })
    .await
    .map_err(|_| "smtp: write timed out".to_owned())?
    .map_err(|e| format!("smtp: write error: {e}"))
}

async fn expect_code<S: AsyncRead + Unpin>(
    reader: &mut BufReader<S>,
    expected: &[u16],
    stage: &str,
) -> Result<(u16, String), String> {
    let (code, text) = read_response(reader).await?;
    if !expected.contains(&code) {
        return Err(format!("smtp: {stage} rejected ({code}): {text}"));
    }
    Ok((code, text))
}

async fn send_session<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    cfg: &SmtpConfig,
    to: &str,
    subject: &str,
    body: &str,
    html_body: Option<&str>,
    ehlo_done: bool,
) -> Result<(), String> {
    let mut reader = BufReader::new(stream);
    let ehlo_name = if cfg.from_address.contains('@') {
        cfg.from_address
            .split('@')
            .nth(1)
            .filter(|d| !d.is_empty())
            .unwrap_or("localhost")
    } else {
        "localhost"
    };

    if !ehlo_done {
        expect_code(&mut reader, &[220], "greeting").await?;
    }
    write_command(reader.get_mut(), &format!("EHLO {ehlo_name}")).await?;
    let (_, ehlo_caps) = expect_code(&mut reader, &[250], "EHLO").await?;

    let user = cfg.username.trim();
    if !user.is_empty() {
        let caps_upper = ehlo_caps.to_ascii_uppercase();
        let prefer_login =
            caps_upper.contains("AUTH ") && !caps_upper.contains("PLAIN") && caps_upper.contains("LOGIN");
        if prefer_login {
            auth_login(&mut reader, user, &cfg.password).await?;
        } else {
            let token = BASE64_STANDARD.encode(format!("\0{user}\0{}", cfg.password).as_bytes());
            write_command(reader.get_mut(), &format!("AUTH PLAIN {token}")).await?;
            let (code, text) = read_response(&mut reader).await?;
            if code != 235 {
                if code == 504 || code == 534 {
                    auth_login(&mut reader, user, &cfg.password).await?;
                } else {
                    return Err(format!("smtp: AUTH PLAIN rejected ({code}): {text}"));
                }
            }
        }
    }

    write_command(reader.get_mut(), &format!("MAIL FROM:<{}>", cfg.from_address)).await?;
    expect_code(&mut reader, &[250], "MAIL FROM").await?;

    write_command(reader.get_mut(), &format!("RCPT TO:<{to}>")).await?;
    expect_code(&mut reader, &[250, 251], "RCPT TO").await?;

    write_command(reader.get_mut(), "DATA").await?;
    expect_code(&mut reader, &[354], "DATA").await?;

    let from_header = if cfg.from_name.trim().is_empty() {
        format!("<{}>", cfg.from_address)
    } else {
        format!("{} <{}>", encode_header_utf8(cfg.from_name.trim()), cfg.from_address)
    };
    let date = Timestamp::now().to_string();
    let msg_id = format!("<{}@{}>", uuid::Uuid::new_v4().simple(), ehlo_name);
    let subject_header = encode_header_utf8(subject);
    let encoded_text = wrap_base64(body.as_bytes());

    let message = if let Some(html) = html_body {
        let boundary = format!("irboard-{}", uuid::Uuid::new_v4().simple());
        let encoded_html = wrap_base64(html.as_bytes());
        format!(
            "From: {from_header}\r\n\
             To: <{to}>\r\n\
             Subject: {subject_header}\r\n\
             Date: {date}\r\n\
             Message-ID: {msg_id}\r\n\
             MIME-Version: 1.0\r\n\
             Content-Type: multipart/alternative; boundary=\"{boundary}\"\r\n\
             \r\n\
             --{boundary}\r\n\
             Content-Type: text/plain; charset=UTF-8\r\n\
             Content-Transfer-Encoding: base64\r\n\
             \r\n\
             {encoded_text}\r\n\
             --{boundary}\r\n\
             Content-Type: text/html; charset=UTF-8\r\n\
             Content-Transfer-Encoding: base64\r\n\
             \r\n\
             {encoded_html}\r\n\
             --{boundary}--\r\n.\r\n"
        )
    } else {
        format!(
            "From: {from_header}\r\n\
             To: <{to}>\r\n\
             Subject: {subject_header}\r\n\
             Date: {date}\r\n\
             Message-ID: {msg_id}\r\n\
             MIME-Version: 1.0\r\n\
             Content-Type: text/plain; charset=UTF-8\r\n\
             Content-Transfer-Encoding: base64\r\n\
             \r\n\
             {encoded_text}\r\n.\r\n"
        )
    };

    timeout(IO_TIMEOUT, async {
        reader.get_mut().write_all(message.as_bytes()).await?;
        reader.get_mut().flush().await
    })
    .await
    .map_err(|_| "smtp: message body write timed out".to_owned())?
    .map_err(|e| format!("smtp: message body write error: {e}"))?;

    expect_code(&mut reader, &[250], "DATA end").await?;
    let _ = write_command(reader.get_mut(), "QUIT").await;
    let _ = read_response(&mut reader).await;
    Ok(())
}

async fn auth_login<S: AsyncRead + AsyncWrite + Unpin>(
    reader: &mut BufReader<S>,
    user: &str,
    password: &str,
) -> Result<(), String> {
    write_command(reader.get_mut(), "AUTH LOGIN").await?;
    expect_code(reader, &[334], "AUTH LOGIN start").await?;
    write_command(reader.get_mut(), &BASE64_STANDARD.encode(user.as_bytes())).await?;
    expect_code(reader, &[334], "AUTH LOGIN user").await?;
    write_command(reader.get_mut(), &BASE64_STANDARD.encode(password.as_bytes())).await?;
    expect_code(reader, &[235], "AUTH LOGIN password").await?;
    Ok(())
}

/// Send a UTF-8 plain-text email directly over SMTP with optional implicit TLS or STARTTLS.
pub async fn send_mail(cfg: &SmtpConfig, to: &str, subject: &str, body: &str) -> Result<(), String> {
    send_mail_html(cfg, to, subject, body, None).await
}

/// Send a UTF-8 email directly over SMTP, emitting `multipart/alternative` when `html_body` is provided.
pub async fn send_mail_html(
    cfg: &SmtpConfig,
    to: &str,
    subject: &str,
    body: &str,
    html_body: Option<&str>,
) -> Result<(), String> {
    let host = cfg.host.trim();
    let to = to.trim();
    let from = cfg.from_address.trim();
    if host.is_empty() {
        return Err("smtp: host is empty".to_owned());
    }
    if cfg.port == 0 {
        return Err("smtp: port is invalid".to_owned());
    }
    if from.is_empty() || !from.contains('@') {
        return Err("smtp: from_address is invalid".to_owned());
    }
    if to.is_empty() || !to.contains('@') {
        return Err("smtp: recipient address is invalid".to_owned());
    }
    reject_header_injection(host, "host")?;
    reject_header_injection(from, "from_address")?;
    reject_header_injection(&cfg.from_name, "from_name")?;
    reject_header_injection(to, "recipient")?;
    reject_header_injection(subject, "subject")?;

    let mut clean_cfg = cfg.clone();
    clean_cfg.host = host.to_owned();
    clean_cfg.from_address = from.to_owned();

    let addr = format!("{host}:{}", cfg.port);
    let tcp = timeout(CONNECT_TIMEOUT, TcpStream::connect(&addr))
        .await
        .map_err(|_| format!("smtp: connection to {addr} timed out"))?
        .map_err(|e| format!("smtp: failed to connect to {addr}: {e}"))?;
    let _ = tcp.set_nodelay(true);

    match clean_cfg.mode() {
        Encryption::Plain => send_session(tcp, &clean_cfg, to, subject, body, html_body, false).await,
        Encryption::ImplicitTls => {
            let connector = build_tls_connector()?;
            let server_name =
                ServerName::try_from(host.to_owned()).map_err(|_| format!("smtp: invalid TLS server name: {host}"))?;
            let tls = timeout(CONNECT_TIMEOUT, connector.connect(server_name, tcp))
                .await
                .map_err(|_| "smtp: TLS handshake timed out".to_owned())?
                .map_err(|e| format!("smtp: TLS handshake failed: {e}"))?;
            send_session(tls, &clean_cfg, to, subject, body, html_body, false).await
        }
        Encryption::StartTls => {
            let mut reader = BufReader::new(tcp);
            expect_code(&mut reader, &[220], "greeting").await?;
            let ehlo_name = from.split('@').nth(1).filter(|d| !d.is_empty()).unwrap_or("localhost");
            write_command(reader.get_mut(), &format!("EHLO {ehlo_name}")).await?;
            expect_code(&mut reader, &[250], "EHLO").await?;
            write_command(reader.get_mut(), "STARTTLS").await?;
            expect_code(&mut reader, &[220], "STARTTLS").await?;
            let tcp = reader.into_inner();
            let connector = build_tls_connector()?;
            let server_name =
                ServerName::try_from(host.to_owned()).map_err(|_| format!("smtp: invalid TLS server name: {host}"))?;
            let tls = timeout(CONNECT_TIMEOUT, connector.connect(server_name, tcp))
                .await
                .map_err(|_| "smtp: STARTTLS handshake timed out".to_owned())?
                .map_err(|e| format!("smtp: STARTTLS handshake failed: {e}"))?;
            send_session(tls, &clean_cfg, to, subject, body, html_body, true).await
        }
    }
}
