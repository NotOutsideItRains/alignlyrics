//! A video's public link: a page anyone can open without an account, for one video and nothing
//! else. It is off until the maker turns it on, apart from sharing with the people here, and
//! turning it off ends the link; turning it on again makes a new one.
use crate::accounts::{self, Who};
use crate::exports::{self, Video};
use crate::server::{blocking, fail, App, Failure, Said};
use crate::library;
use axum::{
    extract::{Path as UrlPath, Request, State},
    http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, put},
    Extension, Json, Router,
};
use serde::{Deserialize, Serialize};
use std::process::Command;
use std::sync::Arc;
use tower::ServiceExt;
use tower_http::services::ServeFile;

/// Asked for without signing in. What opens them is the secret in the address.
pub(crate) fn open(path: &str) -> bool {
    path.starts_with("/v/")
}

fn gone() -> Failure {
    fail(StatusCode::NOT_FOUND, "This link doesn't work. The video may have been taken back.")
}

/// The video a link's last part, `<video>-<secret>`, opens.
fn linked(app: &App, code: &str) -> Result<Video, Failure> {
    let (id, secret) = code.split_once('-').ok_or_else(gone)?;
    let video = exports::one_of(&app.folder, id).ok_or_else(gone)?;
    let right = video.public.as_deref().is_some_and(|kept| same(kept, secret));
    // A removed account's links end with it.
    (right && app.accounts.public(&video.by).is_some()).then_some(video).ok_or_else(gone)
}

/// Compared without stopping at the first difference.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

/// Nothing keeps a copy, so turning a link off is felt at once, and nothing lists or passes it on.
fn private(mut response: Response) -> Response {
    // Kept out of the log, which would otherwise hold the secret.
    response.extensions_mut().insert(Said);
    let headers = response.headers_mut();
    for (name, value) in [
        ("cache-control", "private, no-store"),
        ("referrer-policy", "no-referrer"),
        ("x-robots-tag", "noindex, nofollow"),
        ("x-content-type-options", "nosniff"),
    ] {
        headers.insert(HeaderName::from_static(name), HeaderValue::from_static(value));
    }
    response
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn base(app: &App, headers: &HeaderMap) -> String {
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or_default();
    app.accounts.public_url().unwrap_or_else(|| format!("http://{host}"))
}

fn html(video: &Video, address: &str, explicit: bool, ai: bool) -> String {
    let (title, address) = (escaped(&video.title), escaped(address));
    let (width, height) = match video.format.as_str() {
        "card" => (1080, 1632),
        "wide" => (1920, 1080),
        _ => (1080, 1920),
    };
    let marks = [(explicit, "Explicit"), (ai, "AI-made music")]
        .into_iter()
        .filter(|(on, _)| *on)
        .map(|(_, mark)| format!("<span>{mark}</span>"))
        .collect::<String>();
    let said = if explicit { "A lyrics video. Explicit." } else { "A lyrics video." };
    let rating = if explicit { "<meta name=\"rating\" content=\"adult\">\n" } else { "" };
    format!(
        r##"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title} - AlignLyrics</title>
<meta name="robots" content="noindex, nofollow">
{rating}<meta property="og:site_name" content="AlignLyrics">
<meta property="og:type" content="video.other">
<meta property="og:title" content="{title}">
<meta property="og:description" content="{said}">
<meta property="og:image" content="{address}/preview.jpg">
<meta property="og:video" content="{address}/video.mp4">
<meta property="og:video:url" content="{address}/video.mp4">
<meta property="og:video:secure_url" content="{address}/video.mp4">
<meta property="og:video:type" content="video/mp4">
<meta property="og:video:width" content="{width}">
<meta property="og:video:height" content="{height}">
<meta name="twitter:card" content="summary_large_image">
<meta name="theme-color" content="#7a536a">
<style>
@font-face {{ font-family: Sans; src: url(/font.woff2) format('woff2'); }}
body {{ margin: 0; min-height: 100vh; min-height: 100dvh; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 12px; background: #191216; color: #f0dfe6; font: 16px Sans, system-ui, sans-serif; }}
video {{ width: 100%; max-height: calc(100vh - 160px); max-height: calc(100dvh - 160px); background: #000; }}
h1 {{ margin: 0; padding: 0 16px; font-size: 18px; text-align: center; overflow-wrap: anywhere; }}
p {{ margin: 0; display: flex; gap: 8px; align-items: center; color: #d3c2c9; font-size: 13px; }}
a {{ color: inherit; }}
span {{ padding: 2px 10px; border-radius: 999px; background: #524348; color: #ffd8ec; }}
</style>
</head>
<body>
<video src="{address}/video.mp4" poster="{address}/preview.jpg" controls playsinline autoplay preload="metadata"></video>
<h1>{title}</h1>
<p>{marks}Made with AlignLyrics</p>
<p><a href="https://github.com/NotOutsideItRains/alignlyrics" rel="noopener noreferrer">Source code (AGPL-3.0)</a></p>
</body>
</html>
"##
    )
}

async fn page(State(app): State<Arc<App>>, UrlPath(code): UrlPath<String>, headers: HeaderMap) -> Response {
    let found = blocking(move || {
        let video = linked(&app, &code)?;
        // The song's marks, when the song is still here.
        let tags = app.song(&video.song).ok().and_then(|path| library::tags(&path)).unwrap_or_default();
        let address = format!("{}/v/{code}", base(&app, &headers));
        Ok(html(&video, &address, tags.explicit, tags.ai))
    })
    .await;
    private(match found {
        Ok(page) => {
            let policy = "default-src 'none'; style-src 'unsafe-inline'; img-src *; media-src *; font-src 'self'";
            ([(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CONTENT_SECURITY_POLICY, policy)], page).into_response()
        }
        Err(why) => why.into_response(),
    })
}

/// The video itself, read from disk in pieces, with ranges for seeking.
async fn video(State(app): State<Arc<App>>, UrlPath(code): UrlPath<String>, request: Request) -> Response {
    private(match linked(&app, &code) {
        Ok(video) => match ServeFile::new(exports::file_of(&app.folder, &video.id, "mp4")).oneshot(request).await {
            Ok(response) => response.into_response(),
            Err(never) => match never {},
        },
        Err(why) => why.into_response(),
    })
}

/// A frame of the video, for the link's preview. Made once.
async fn preview(State(app): State<Arc<App>>, UrlPath(code): UrlPath<String>) -> Response {
    let found = blocking(move || {
        let video = linked(&app, &code)?;
        let kept = exports::file_of(&app.folder, &video.id, "jpg");
        if let Ok(bytes) = std::fs::read(&kept) {
            return Ok(bytes);
        }
        let failed = || fail(StatusCode::NOT_FOUND, "No preview.");
        let out = Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-ss", "1", "-i"])
            .arg(exports::file_of(&app.folder, &video.id, "mp4"))
            .args(["-frames:v", "1", "-vf", "scale=540:-2", "-q:v", "4", "-f", "mjpeg", "pipe:1"])
            .output()
            .map_err(|_| failed())?;
        if !out.status.success() || out.stdout.is_empty() {
            return Err(failed());
        }
        let _ = std::fs::write(&kept, &out.stdout);
        Ok(out.stdout)
    })
    .await;
    private(match found {
        Ok(bytes) => ([(header::CONTENT_TYPE, "image/jpeg")], bytes).into_response(),
        Err(why) => why.into_response(),
    })
}

#[derive(Deserialize)]
struct Choice {
    on: bool,
}

#[derive(Serialize)]
struct Link {
    url: Option<String>,
    /// No public address is set, so the link only works where this one was opened.
    local: bool,
}

/// Only the maker opens a video to the world. The owner, whose server it is, may close any.
async fn choose(
    State(app): State<Arc<App>>,
    Extension(who): Extension<Who>,
    UrlPath(id): UrlPath<String>,
    headers: HeaderMap,
    Json(choice): Json<Choice>,
) -> Result<Json<Link>, Failure> {
    blocking(move || {
        let fresh = accounts::random(16)?;
        let video = exports::edit(&app.folder, &id, |v| {
            if v.by != who.id && (choice.on || !who.owner()) {
                return Err(fail(StatusCode::FORBIDDEN, "Only the person who made a video can give it a public link."));
            }
            v.public = choice.on.then(|| v.public.take().unwrap_or(fresh));
            Ok(())
        })?;
        let url = video.public.map(|secret| format!("{}/v/{}-{secret}", base(&app, &headers), video.id));
        Ok(Json(Link { url, local: app.accounts.public_url().is_none() }))
    })
    .await
}

pub(crate) fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/v/{code}", get(page))
        .route("/v/{code}/video.mp4", get(video))
        .route("/v/{code}/preview.jpg", get(preview))
        .route("/api/videos/{id}/public", put(choose))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_cannot_leave_the_page() {
        let video: Video = serde_json::from_str(r#"{"id":"a1","title":"\"><script>x</script>","format":"card","made":1}"#).unwrap();
        let page = html(&video, "https://a.example/v/a1-ff", true, false);
        assert!(!page.contains("<script>"));
        assert!(page.contains("Explicit") && !page.contains("AI-made"));
        assert!(video.public.is_none());
    }
}
