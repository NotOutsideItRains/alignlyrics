//! The terms of use and the privacy policy, open to anyone. Who to write to and the youngest age
//! allowed are this server's own settings, so a copy run by someone else names them, not us.
use crate::accounts::Who;
use crate::server::{fail, App, Failure};
use axum::{
    extract::State,
    http::{header, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::get,
    Extension, Json, Router,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Asked for without signing in.
pub(crate) fn open(path: &str) -> bool {
    matches!(path, "/terms" | "/privacy")
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    contact: String,
    age: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { contact: String::new(), age: 16 }
    }
}

fn file(folder: &Path) -> PathBuf {
    folder.join("legal.json")
}

fn read(folder: &Path) -> Settings {
    std::fs::read_to_string(file(folder)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// An email address or a web page, and nothing that could be mistaken for one.
fn tidy(typed: &str) -> Option<String> {
    let typed = typed.trim();
    let plain = typed.len() <= 200 && !typed.chars().any(|c| c.is_whitespace() || c.is_control() || "<>\"'".contains(c));
    let email = typed.split_once('@').is_some_and(|(name, host)| !name.is_empty() && host.contains('.') && !host.contains('@')) && !typed.contains(':');
    (typed.is_empty() || plain && (email || typed.starts_with("https://"))).then(|| typed.to_string())
}

fn filled(body: &str, settings: &Settings) -> String {
    let contact = escaped(&settings.contact);
    let write = if contact.is_empty() {
        "ask the person who runs this server, or whoever invited you".to_string()
    } else if contact.starts_with("https://") {
        format!("write through <a href=\"{contact}\" rel=\"noopener noreferrer\">{contact}</a>")
    } else {
        format!("write to <a href=\"mailto:{contact}\">{contact}</a>")
    };
    // The age first, so that nothing typed as a contact is filled in again.
    body.replace("{age}", &settings.age.to_string()).replace("{contact}", &write)
}

fn page(app: &App, title: &str, body: &str) -> Response {
    let body = filled(body, &read(&app.accounts.folder));
    let html = format!(
        r##"<!DOCTYPE html>
<html lang="en" data-theme="expressive">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title} · AlignLyrics</title>
<link rel="stylesheet" href="/public.css">
<style>main {{ max-width: 720px; }} h1 {{ font-size: clamp(34px, 6vw, 48px); margin-top: 32px; }} h2 {{ font-size: 22px; margin-top: 32px; }} ul {{ padding-left: 20px; }} li {{ list-style: disc; margin-bottom: 6px; }}</style>
<script>document.documentElement.dataset.themeMode = localStorage.getItem('alignlyrics-mode') ?? (matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light');</script>
</head>
<body>
<header class="top"><a class="brand" href="/">AlignLyrics</a><a href="/terms">Terms</a> <a href="/privacy">Privacy</a></header>
<main>
{body}
</main>
</body>
</html>
"##
    );
    ([(header::CACHE_CONTROL, "no-cache")], Html(html)).into_response()
}

async fn terms(State(app): State<Arc<App>>) -> Response {
    page(&app, "Terms of use", include_str!("../web/terms.html"))
}

async fn privacy(State(app): State<Arc<App>>) -> Response {
    page(&app, "Privacy policy", include_str!("../web/privacy.html"))
}

async fn settings(State(app): State<Arc<App>>, Extension(who): Extension<Who>) -> Result<Json<Settings>, Failure> {
    who.only_owner()?;
    Ok(Json(read(&app.accounts.folder)))
}

async fn save(State(app): State<Arc<App>>, Extension(who): Extension<Who>, Json(wanted): Json<Settings>) -> Result<StatusCode, Failure> {
    who.only_owner()?;
    let contact = tidy(&wanted.contact).ok_or_else(|| fail(StatusCode::BAD_REQUEST, "The contact is an email address or an https address."))?;
    if !(13..=21).contains(&wanted.age) {
        return Err(fail(StatusCode::BAD_REQUEST, "The youngest age is between 13 and 21."));
    }
    let folder = &app.accounts.folder;
    let text = serde_json::to_vec_pretty(&Settings { contact, age: wanted.age }).unwrap_or_default();
    std::fs::create_dir_all(folder)
        .and_then(|()| std::fs::write(file(folder), text))
        .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("Could not save: {e}")))?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/terms", get(terms))
        .route("/privacy", get(privacy))
        .route("/api/account/legal", get(settings).put(save))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_in_this_servers_own_contact() {
        let set = |contact: &str| Settings { contact: contact.into(), age: 16 };
        assert_eq!(filled("{age}: {contact}.", &set("a@b.example")), "16: write to <a href=\"mailto:a@b.example\">a@b.example</a>.");
        assert!(filled("{contact}", &set("")).starts_with("ask the person"));
        for body in [include_str!("../web/terms.html"), include_str!("../web/privacy.html")] {
            let page = filled(body, &set("a@b.example"));
            assert!(!page.contains('{') && !page.contains('}'));
        }
    }

    #[test]
    fn takes_only_an_address() {
        assert_eq!(tidy(" a@b.example ").as_deref(), Some("a@b.example"));
        assert_eq!(tidy("").as_deref(), Some(""));
        assert!(tidy("https://b.example/contact").is_some());
        for wrong in ["a", "a@b", "javascript:a@b.c", "<a@b.example>", "a b@c.example"] {
            assert!(tidy(wrong).is_none(), "{wrong}");
        }
    }
}
