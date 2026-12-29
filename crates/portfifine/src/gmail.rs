//! Native Gmail unread counter via the Atom feed with DPAPI-sealed Google App Password.

use std::path::PathBuf;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use deckcore::GmailState;
use serde_json::Value;

fn creds_path() -> Option<PathBuf> {
    winsys::app_dir().map(|d| d.join("gmail.dat"))
}

/// Loads DPAPI-sealed Gmail credentials (`{"email":"...","app_password":"..."}`).
fn load_creds(email_override: &str) -> Option<(String, String)> {
    let bytes = std::fs::read(creds_path()?).ok()?;
    let plain = winsys::dpapi_unprotect(&bytes)?;
    let v: Value = serde_json::from_slice(&plain).ok()?;
    let pass = v["app_password"].as_str()?.trim().replace(' ', "");
    if pass.is_empty() {
        return None;
    }
    let email = if !email_override.trim().is_empty() {
        email_override.trim().to_string()
    } else {
        v["email"].as_str().unwrap_or_default().trim().to_string()
    };
    if email.is_empty() {
        return None;
    }
    Some((email, pass))
}

/// Fetches Gmail unread count from the official Atom feed using a DPAPI-stored App Password.
pub fn fetch(email_override: &str) -> GmailState {
    let Some((email, pass)) = load_creds(email_override) else {
        return GmailState { unread: 0, latest_subject: String::new(), configured: false };
    };
    let auth = format!("Basic {}", B64.encode(format!("{email}:{pass}")));
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(15))
        .user_agent(concat!("Portfifine/", env!("CARGO_PKG_VERSION")))
        .build();
    let Ok(resp) = agent
        .get("https://mail.google.com/mail/feed/atom")
        .set("Authorization", &auth)
        .call()
    else {
        return GmailState { unread: 0, latest_subject: String::new(), configured: true };
    };
    let Ok(xml) = resp.into_string() else {
        return GmailState { unread: 0, latest_subject: String::new(), configured: true };
    };
    let unread = extract_tag(&xml, "fullcount").and_then(|s| s.trim().parse::<u32>().ok()).unwrap_or(0);
    let latest_subject = xml
        .split_once("<entry>")
        .and_then(|(_, rest)| extract_tag(rest, "title"))
        .map(decode_xml)
        .unwrap_or_default();
    GmailState { unread, latest_subject, configured: true }
}

fn extract_tag<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let (_, after) = xml.split_once(&open)?;
    let (inner, _) = after.split_once(&close)?;
    Some(inner)
}

fn decode_xml(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
}
