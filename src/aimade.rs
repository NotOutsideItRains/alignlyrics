//! Whether a song's music was made by AI, as the services that say so report it: the music server
//! (TIDAL's mark), Unison, and, when switched on, YouTube's own "Made with AI" label. None of them
//! can say a song is human-made, so a silent answer only means no label is known.
use crate::lyrics::{self, Song};
use crate::sources;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub enum From {
    Undertow,
    Unison,
    YouTube,
}

fn video_id(id: &str) -> bool {
    id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// An answer and its status, or nothing when the service couldn't be reached.
fn read(response: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Option<(u16, Value)> {
    let response = response.ok()?;
    let status = response.status().as_u16();
    let body = response.into_body().with_config().limit(5 * 1024 * 1024).read_to_string().ok()?;
    Some((status, serde_json::from_str(&body).unwrap_or(Value::Null)))
}

fn ask_unison(query: &str) -> Option<(u16, Value)> {
    let url = format!("https://unison.boidu.dev/lyrics?{query}");
    let request = sources::agent().get(&url).config().http_status_as_error(false);
    read(request.timeout_global(Some(Duration::from_secs(10))).build().call())
}

/// Unison's word on a song: by its YouTube video when it has one, else by name. None when Unison
/// couldn't be asked, so that it is asked again.
pub fn unison(video: Option<&str>, song: &Song) -> Option<bool> {
    if let Some(video) = video.filter(|v| video_id(v)) {
        match ask_unison(&format!("v={video}"))? {
            (200, got) => return Some(got["data"]["aiGenerated"] == true),
            (404, _) => {}
            _ => return None,
        }
    }
    if song.title.is_empty() || song.artists.is_empty() {
        return Some(false);
    }
    match ask_unison(&lyrics::about(song, ["song", "artist", "album", "duration"]))? {
        (200, got) => Some(labelled_by_unison(&got, song)),
        (404, _) => Some(false),
        _ => None,
    }
}

/// An answer found by name counts only when it is for this song.
fn labelled_by_unison(got: &Value, song: &Song) -> bool {
    let data = &got["data"];
    let field = |name: &str| data[name].as_str().unwrap_or_default();
    data["aiGenerated"] == true && lyrics::same(song, field("song"), field("artist"), data["duration"].as_f64())
}

/// Whether YouTube labels the video "Made with AI". YouTube has no field for it, so this reads the
/// "How this was made" box of the watch page's data.
pub fn youtube(video: &str) -> Option<bool> {
    if !video_id(video) {
        return Some(false);
    }
    let asked = json!({
        "context": { "client": { "clientName": "WEB", "clientVersion": "2.20261220.01.00", "hl": "en", "gl": "US" } },
        "videoId": video,
    });
    let request = sources::agent().post("https://www.youtube.com/youtubei/v1/next?prettyPrint=false");
    let request = request.config().http_status_as_error(false).timeout_global(Some(Duration::from_secs(12))).build();
    let (status, page) = read(request.header("Content-Type", "application/json").send(asked.to_string()))?;
    // Anything but a watch page says nothing either way.
    (status == 200 && page["contents"].is_object()).then(|| labelled_by_youtube(&page))
}

/// Only the box's own heading counts: titles, comments and other videos' badges can say anything.
fn labelled_by_youtube(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.iter().any(|(key, inner)| match key.as_str() {
            "howThisWasMadeSectionViewModel" => inner["bodyHeader"]["content"] == "Made with AI",
            _ => labelled_by_youtube(inner),
        }),
        Value::Array(list) => list.iter().any(labelled_by_youtube),
        _ => false,
    }
}

/// Who says the song is AI-made, asking Unison and, if `ask_youtube`, YouTube. The second value is
/// false when one of them couldn't be reached. The music server's mark is read where its tracks are.
pub fn elsewhere(ask_youtube: bool, video: Option<&str>, song: &Song) -> (Option<From>, bool) {
    let unison = unison(video, song);
    if unison == Some(true) {
        return (Some(From::Unison), true);
    }
    let youtube = match video.filter(|_| ask_youtube) {
        Some(video) => youtube(video),
        None => Some(false),
    };
    if youtube == Some(true) {
        return (Some(From::YouTube), true);
    }
    (None, unison.is_some() && youtube.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song() -> Song {
        Song { title: "I Hate That I Like You".into(), artists: "gasia".into(), album: String::new(), duration: None }
    }

    #[test]
    fn takes_unisons_flag_only_for_this_song() {
        let got = json!({"data": {"song": "I Hate That I Like You", "artist": "gasia", "aiGenerated": true}});
        assert!(labelled_by_unison(&got, &song()));
        assert!(!labelled_by_unison(&got, &Song { artists: "Someone".into(), ..song() }));
        assert!(!labelled_by_unison(&json!({"data": {"song": "I Hate That I Like You", "artist": "gasia"}}), &song()));
    }

    #[test]
    fn reads_only_youtubes_own_heading() {
        let page = |heading: &str| json!({"contents": [{"howThisWasMadeSectionViewModel": {"bodyHeader": {"content": heading}}}]});
        assert!(labelled_by_youtube(&page("Made with AI")));
        assert!(!labelled_by_youtube(&page("Altered or synthetic content")));
        assert!(!labelled_by_youtube(&json!({"contents": {"title": "Made with AI", "label": "AI: Content was made with AI"}})));
    }

    #[test]
    #[ignore = "asks the real Unison and YouTube"]
    fn finds_the_announced_example() {
        assert_eq!(unison(Some("h6gDLCZVGRc"), &song()), Some(true));
        assert_eq!(unison(None, &song()), Some(true));
        assert_eq!(youtube("h6gDLCZVGRc"), Some(true));
        assert_eq!(youtube("dQw4w9WgXcQ"), Some(false));
    }
}
