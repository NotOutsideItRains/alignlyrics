//! Following, comments, notifications and TunePlayer's sharing, all in `social.json` beside the
//! accounts. One account has one follow list, whichever side of the app it is looking at.
//!
//! Liked songs and what you are playing are yours alone until you choose to show them.
use crate::accounts::{Public, Who};
use crate::exports::{self, Video};
use crate::server::{blocking, fail, App, Failure};
use axum::{
    extract::{Path as UrlPath, State},
    http::StatusCode,
    routing::{delete, get, post, put},
    Extension, Json, Router,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MOST_NOTES: usize = 100;
const MOST_COMMENTS: usize = 500;
const LONGEST_COMMENT: usize = 500;
const MOST_LIKED: usize = 2000;
/// A player that has said nothing for this long has stopped.
const STILL_PLAYING: Duration = Duration::from_secs(90);

/// A song as TunePlayer knows it.
#[derive(Clone, Serialize, Deserialize, Debug)]
pub(crate) struct Track {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub artists: String,
    #[serde(default)]
    pub cover: Option<String>,
    /// Set when it is one of the songs in the library here.
    #[serde(default)]
    pub file: Option<String>,
}

fn line(text: &str, most: usize) -> String {
    text.chars().filter(|c| !c.is_control()).take(most).collect::<String>().trim().to_string()
}

impl Track {
    /// What one account sends is shown to another, so it is cut to size, and a cover can only be a
    /// web picture or one of ours.
    fn checked(self) -> Result<Track, Failure> {
        let track = Track {
            id: line(&self.id, 300),
            title: line(&self.title, 200),
            artists: line(&self.artists, 200),
            // Nothing that would step out of those two addresses.
            cover: self.cover.filter(|c| c.len() <= 1000 && !c.contains("..") && !c.contains('\\') && !c.to_ascii_lowercase().contains("%2e") && (c.starts_with("https://") || c.starts_with("/api/songs/") || c.starts_with("/api/details/cover/"))),
            file: self.file.map(|f| line(&f, 300)).filter(|f| !f.is_empty()),
        };
        if track.id.is_empty() || track.title.is_empty() {
            return Err(fail(StatusCode::BAD_REQUEST, "That isn't a song."));
        }
        Ok(track)
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Comment {
    id: u64,
    by: String,
    text: String,
    at: u64,
}

#[derive(Clone, Serialize, Deserialize)]
struct Note {
    /// "follow", "like", "comment" or "song"
    kind: String,
    by: String,
    at: u64,
    #[serde(default)]
    video: Option<String>,
    #[serde(default)]
    track: Option<Track>,
    #[serde(default)]
    read: bool,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Social {
    /// Who each account follows.
    follows: HashMap<String, BTreeSet<String>>,
    comments: HashMap<String, Vec<Comment>>,
    notes: HashMap<String, Vec<Note>>,
    liked: HashMap<String, Vec<Track>>,
    show_liked: BTreeSet<String>,
    share_playing: BTreeSet<String>,
    last_comment: u64,
}

impl Social {
    pub(crate) fn follows(&self, from: &str, to: &str) -> bool {
        self.follows.get(from).is_some_and(|all| all.contains(to))
    }

    pub(crate) fn comments_on(&self, video: &str) -> usize {
        self.comments.get(video).map_or(0, Vec::len)
    }

    /// Tells an account something, once: the same news again only moves it to the top.
    fn tell(&mut self, to: &str, kind: &str, by: &str, video: Option<&str>, track: Option<Track>) {
        if to == by {
            return;
        }
        let notes = self.notes.entry(to.to_string()).or_default();
        let about = track.as_ref().map(|t| t.id.clone());
        notes.retain(|n| {
            kind == "comment" || n.kind != kind || n.by != by || n.video.as_deref() != video || n.track.as_ref().map(|t| &t.id) != about.as_ref()
        });
        notes.insert(0, Note { kind: kind.into(), by: by.into(), at: now(), video: video.map(String::from), track, read: false });
        notes.truncate(MOST_NOTES);
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

static FILE: Mutex<()> = Mutex::new(());

fn lock() -> MutexGuard<'static, ()> {
    FILE.lock().unwrap_or_else(|e| e.into_inner())
}

fn broken(e: impl std::fmt::Display) -> Failure {
    fail(StatusCode::INTERNAL_SERVER_ERROR, format!("Could not keep that: {e}"))
}

fn read_unlocked(app: &App) -> Result<Social, Failure> {
    match std::fs::read_to_string(app.accounts.folder.join("social.json")) {
        // A damaged file stops here, so it is never written over.
        Ok(text) => serde_json::from_str(&text).map_err(broken),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Social::default()),
        Err(e) => Err(broken(e)),
    }
}

pub(crate) fn read(app: &App) -> Result<Social, Failure> {
    let _one = lock();
    read_unlocked(app)
}

fn change<T>(app: &App, with: impl FnOnce(&mut Social) -> Result<T, Failure>) -> Result<T, Failure> {
    let _one = lock();
    let mut social = read_unlocked(app)?;
    let out = with(&mut social)?;
    let folder = &app.accounts.folder;
    let part = folder.join("social.json.part");
    std::fs::create_dir_all(folder)
        .and_then(|()| std::fs::write(&part, serde_json::to_vec(&social)?))
        .and_then(|()| std::fs::rename(&part, folder.join("social.json")))
        .map_err(broken)?;
    Ok(out)
}

impl Social {
    /// Everything by or about these accounts, and what was said under the videos that went.
    fn erase(&mut self, gone: &[String], videos: &[String]) {
        let left = |id: &String| !gone.contains(id);
        self.follows.retain(|id, _| left(id));
        self.follows.values_mut().for_each(|all| all.retain(left));
        self.comments.retain(|video, _| !videos.contains(video));
        self.comments.values_mut().for_each(|all| all.retain(|c| left(&c.by)));
        self.notes.retain(|id, _| left(id));
        let kept = |n: &Note| left(&n.by) && n.video.as_ref().is_none_or(|v| !videos.contains(v));
        self.notes.values_mut().for_each(|all| all.retain(kept));
        self.liked.retain(|id, _| left(id));
        self.show_liked.retain(left);
        self.share_playing.retain(left);
    }
}

pub(crate) fn erase(app: &App, gone: &[String], videos: &[String]) -> Result<(), Failure> {
    if let Some(playing) = PLAYING.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        playing.retain(|id, _| !gone.contains(id));
    }
    change(app, |s| {
        s.erase(gone, videos);
        Ok(())
    })
}

/// The maker of a video hears that someone liked it.
pub(crate) fn liked_video(app: &App, who: &Who, video: &Video) -> Result<(), Failure> {
    change(app, |s| {
        s.tell(&video.by, "like", &who.id, Some(&video.id), None);
        Ok(())
    })
}

fn known(app: &App, id: &str) -> Result<Public, Failure> {
    app.accounts.public(id).ok_or_else(|| fail(StatusCode::NOT_FOUND, "No such profile."))
}

/* ---------- People ---------- */

#[derive(Serialize)]
struct Listed {
    #[serde(flatten)]
    person: Public,
    followed: bool,
    me: bool,
}

async fn people(State(app): State<Arc<App>>, Extension(who): Extension<Who>) -> Result<Json<Vec<Listed>>, Failure> {
    blocking(move || {
        let social = read(&app)?;
        let listed = |person: Public| Listed { followed: social.follows(&who.id, &person.id), me: person.id == who.id, person };
        Ok(Json(app.accounts.everyone().into_iter().map(listed).collect()))
    })
    .await
}

#[derive(Deserialize)]
struct Choice {
    on: bool,
}

async fn follow(
    State(app): State<Arc<App>>,
    Extension(who): Extension<Who>,
    UrlPath(id): UrlPath<String>,
    Json(choice): Json<Choice>,
) -> Result<StatusCode, Failure> {
    blocking(move || {
        known(&app, &id)?;
        if id == who.id {
            return Err(fail(StatusCode::BAD_REQUEST, "That is you."));
        }
        change(&app, |s| {
            let mine = s.follows.entry(who.id.clone()).or_default();
            if choice.on {
                if mine.insert(id.clone()) {
                    s.tell(&id, "follow", &who.id, None, None);
                }
            } else {
                mine.remove(&id);
            }
            Ok(StatusCode::NO_CONTENT)
        })
    })
    .await
}

/// What a profile shows besides its videos.
#[derive(Serialize)]
pub(crate) struct Standing {
    followers: usize,
    following: usize,
    followed: bool,
    /// None unless it is yours or they chose to show it.
    liked: Option<Vec<Track>>,
    /// Only for followers, and only when they share it.
    playing: Option<Track>,
}

pub(crate) fn standing(app: &App, who: &Who, id: &str) -> Result<Standing, Failure> {
    let social = read(app)?;
    let there = |a: &String| app.accounts.public(a).is_some();
    let me = id == who.id;
    let followed = social.follows(&who.id, id);
    Ok(Standing {
        followers: social.follows.iter().filter(|(from, to)| to.contains(id) && there(from)).count(),
        following: social.follows.get(id).map_or(0, |all| all.iter().filter(|a| there(a)).count()),
        followed,
        liked: (me || social.show_liked.contains(id)).then(|| social.liked.get(id).cloned().unwrap_or_default()),
        playing: (followed && social.share_playing.contains(id)).then(|| playing_now(id)).flatten(),
    })
}

/* ---------- Comments ---------- */

#[derive(Serialize)]
struct Said {
    id: u64,
    text: String,
    at: u64,
    by: Public,
    /// Whether you may delete it: it is yours, on your video, or this is your computer.
    can_delete: bool,
}

fn video(app: &App, who: &Who, id: &str) -> Result<Video, Failure> {
    let found = exports::all(&app.folder).into_iter().find(|v| v.id == id && v.open_to(who));
    found.ok_or_else(|| fail(StatusCode::NOT_FOUND, "No such video."))
}

fn said(app: &App, who: &Who, video: &Video, social: &Social) -> Vec<Said> {
    let all = social.comments.get(&video.id).into_iter().flatten();
    all.filter_map(|c| {
        let can_delete = c.by == who.id || video.by == who.id || who.owner();
        Some(Said { id: c.id, text: c.text.clone(), at: c.at, by: app.accounts.public(&c.by)?, can_delete })
    })
    .collect()
}

async fn comments(State(app): State<Arc<App>>, Extension(who): Extension<Who>, UrlPath(id): UrlPath<String>) -> Result<Json<Vec<Said>>, Failure> {
    blocking(move || {
        let video = video(&app, &who, &id)?;
        Ok(Json(said(&app, &who, &video, &read(&app)?)))
    })
    .await
}

#[derive(Deserialize)]
struct Written {
    text: String,
}

async fn comment(
    State(app): State<Arc<App>>,
    Extension(who): Extension<Who>,
    UrlPath(id): UrlPath<String>,
    Json(written): Json<Written>,
) -> Result<Json<Vec<Said>>, Failure> {
    blocking(move || {
        let video = video(&app, &who, &id)?;
        let text = line(&written.text, LONGEST_COMMENT);
        if text.is_empty() {
            return Err(fail(StatusCode::BAD_REQUEST, "Write something first."));
        }
        change(&app, |s| {
            s.last_comment += 1;
            let comment = Comment { id: s.last_comment, by: who.id.clone(), text, at: now() };
            let all = s.comments.entry(video.id.clone()).or_default();
            if all.len() >= MOST_COMMENTS {
                return Err(fail(StatusCode::TOO_MANY_REQUESTS, "This video has as many comments as it can hold."));
            }
            all.push(comment);
            s.tell(&video.by, "comment", &who.id, Some(&video.id), None);
            Ok(())
        })?;
        Ok(Json(said(&app, &who, &video, &read(&app)?)))
    })
    .await
}

async fn delete_comment(
    State(app): State<Arc<App>>,
    Extension(who): Extension<Who>,
    UrlPath((id, comment)): UrlPath<(String, u64)>,
) -> Result<Json<Vec<Said>>, Failure> {
    blocking(move || {
        let video = video(&app, &who, &id)?;
        change(&app, |s| {
            let all = s.comments.entry(video.id.clone()).or_default();
            let at = all.iter().position(|c| c.id == comment).ok_or_else(|| fail(StatusCode::NOT_FOUND, "No such comment."))?;
            if all[at].by != who.id && video.by != who.id && !who.owner() {
                return Err(fail(StatusCode::FORBIDDEN, "That isn't your comment to delete."));
            }
            all.remove(at);
            Ok(())
        })?;
        Ok(Json(said(&app, &who, &video, &read(&app)?)))
    })
    .await
}

/* ---------- Notifications ---------- */

#[derive(Serialize)]
struct News {
    kind: String,
    at: u64,
    read: bool,
    by: Public,
    video: Option<String>,
    title: Option<String>,
    track: Option<Track>,
}

#[derive(Serialize)]
struct Inbox {
    unread: usize,
    items: Vec<News>,
}

async fn notifications(State(app): State<Arc<App>>, Extension(who): Extension<Who>) -> Result<Json<Inbox>, Failure> {
    blocking(move || {
        let social = read(&app)?;
        let notes = social.notes.get(&who.id).map(Vec::as_slice).unwrap_or_default();
        let videos = if notes.iter().any(|n| n.video.is_some()) { exports::all(&app.folder) } else { Vec::new() };
        let items: Vec<News> = notes
            .iter()
            .filter_map(|n| {
                let title = match &n.video {
                    // A video since deleted, or taken back by its maker, is no longer news.
                    Some(id) => Some(videos.iter().find(|v| &v.id == id && v.open_to(&who))?.title.clone()),
                    None => None,
                };
                let by = app.accounts.public(&n.by)?;
                Some(News { kind: n.kind.clone(), at: n.at, read: n.read, by, video: n.video.clone(), title, track: n.track.clone() })
            })
            .collect();
        Ok(Json(Inbox { unread: items.iter().filter(|n| !n.read).count(), items }))
    })
    .await
}

async fn seen_notifications(State(app): State<Arc<App>>, Extension(who): Extension<Who>) -> Result<StatusCode, Failure> {
    blocking(move || {
        change(&app, |s| {
            s.notes.entry(who.id.clone()).or_default().iter_mut().for_each(|n| n.read = true);
            Ok(StatusCode::NO_CONTENT)
        })
    })
    .await
}

/* ---------- TunePlayer ---------- */

/// What each account is playing, kept only while the app runs.
static PLAYING: Mutex<Option<HashMap<String, (Track, Instant)>>> = Mutex::new(None);

fn playing_now(id: &str) -> Option<Track> {
    let playing = PLAYING.lock().unwrap_or_else(|e| e.into_inner());
    let (track, heard) = playing.as_ref()?.get(id)?;
    (heard.elapsed() < STILL_PLAYING).then(|| track.clone())
}

#[derive(Serialize)]
struct Friend {
    person: Public,
    track: Track,
}

#[derive(Serialize)]
struct Mine {
    show_liked: bool,
    share_playing: bool,
    liked: Vec<Track>,
    /// The people you follow who are playing something and share it.
    friends: Vec<Friend>,
}

async fn mine(State(app): State<Arc<App>>, Extension(who): Extension<Who>) -> Result<Json<Mine>, Failure> {
    blocking(move || {
        let social = read(&app)?;
        let friends = social
            .follows
            .get(&who.id)
            .into_iter()
            .flatten()
            .filter(|id| social.share_playing.contains(*id))
            .filter_map(|id| Some(Friend { person: app.accounts.public(id)?, track: playing_now(id)? }))
            .collect();
        Ok(Json(Mine {
            show_liked: social.show_liked.contains(&who.id),
            share_playing: social.share_playing.contains(&who.id),
            liked: social.liked.get(&who.id).cloned().unwrap_or_default(),
            friends,
        }))
    })
    .await
}

#[derive(Deserialize)]
struct Shows {
    show_liked: Option<bool>,
    share_playing: Option<bool>,
}

fn set(all: &mut BTreeSet<String>, id: &str, on: Option<bool>) {
    match on {
        Some(true) => {
            all.insert(id.to_string());
        }
        Some(false) => {
            all.remove(id);
        }
        None => {}
    }
}

async fn shows(State(app): State<Arc<App>>, Extension(who): Extension<Who>, Json(wanted): Json<Shows>) -> Result<StatusCode, Failure> {
    blocking(move || {
        change(&app, |s| {
            set(&mut s.show_liked, &who.id, wanted.show_liked);
            set(&mut s.share_playing, &who.id, wanted.share_playing);
            Ok(StatusCode::NO_CONTENT)
        })
    })
    .await
}

#[derive(Deserialize)]
struct Liking {
    track: Track,
    on: bool,
}

async fn like_song(State(app): State<Arc<App>>, Extension(who): Extension<Who>, Json(wanted): Json<Liking>) -> Result<StatusCode, Failure> {
    blocking(move || {
        let track = wanted.track.checked()?;
        change(&app, |s| {
            let all = s.liked.entry(who.id.clone()).or_default();
            all.retain(|t| t.id != track.id);
            if wanted.on {
                all.insert(0, track);
                all.truncate(MOST_LIKED);
            }
            Ok(StatusCode::NO_CONTENT)
        })
    })
    .await
}

#[derive(Deserialize)]
struct Playing {
    track: Option<Track>,
}

/// TunePlayer says what it is playing. Nothing is held for someone who hasn't turned sharing on.
async fn playing(State(app): State<Arc<App>>, Extension(who): Extension<Who>, Json(wanted): Json<Playing>) -> Result<StatusCode, Failure> {
    blocking(move || {
        let sharing = read(&app)?.share_playing.contains(&who.id);
        let track = wanted.track.filter(|_| sharing).map(Track::checked).transpose()?;
        let mut playing = PLAYING.lock().unwrap_or_else(|e| e.into_inner());
        let playing = playing.get_or_insert_with(HashMap::new);
        match track {
            Some(track) => playing.insert(who.id, (track, Instant::now())),
            None => playing.remove(&who.id),
        };
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

#[derive(Deserialize)]
struct Sent {
    to: String,
    track: Track,
}

async fn send(State(app): State<Arc<App>>, Extension(who): Extension<Who>, Json(wanted): Json<Sent>) -> Result<StatusCode, Failure> {
    blocking(move || {
        known(&app, &wanted.to)?;
        if wanted.to == who.id {
            return Err(fail(StatusCode::BAD_REQUEST, "That is you."));
        }
        let track = wanted.track.checked()?;
        change(&app, |s| {
            s.tell(&wanted.to, "song", &who.id, None, Some(track));
            Ok(StatusCode::NO_CONTENT)
        })
    })
    .await
}

pub(crate) fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/api/people", get(people))
        .route("/api/people/{id}/follow", put(follow))
        .route("/api/videos/{id}/comments", get(comments).post(comment))
        .route("/api/videos/{id}/comments/{comment}", delete(delete_comment))
        .route("/api/notifications", get(notifications))
        .route("/api/notifications/read", post(seen_notifications))
        .route("/api/social", get(mine))
        .route("/api/social/settings", put(shows))
        .route("/api/social/liked", put(like_song))
        .route("/api/social/playing", put(playing))
        .route("/api/social/send", post(send))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_news_is_told_once_but_every_comment_is() {
        let mut social = Social::default();
        social.tell("a", "like", "b", Some("v"), None);
        social.tell("a", "like", "b", Some("v"), None);
        social.tell("a", "comment", "b", Some("v"), None);
        social.tell("a", "comment", "b", Some("v"), None);
        social.tell("a", "like", "a", Some("v"), None);
        assert_eq!(social.notes["a"].len(), 3);
    }

    #[test]
    fn a_removed_account_leaves_nothing_social() {
        let mut social = Social::default();
        for (from, to) in [("gone", "stays"), ("stays", "gone"), ("stays", "other")] {
            social.follows.entry(from.into()).or_default().insert(to.into());
        }
        let said = |id, by: &str| Comment { id, by: by.into(), text: "hi".into(), at: 0 };
        social.comments.insert("kept".into(), vec![said(1, "gone"), said(2, "stays")]);
        social.comments.insert("theirs".into(), vec![said(3, "stays")]);
        social.tell("stays", "follow", "gone", None, None);
        social.tell("stays", "like", "other", Some("theirs"), None);
        social.tell("stays", "like", "other", Some("kept"), None);
        social.tell("gone", "follow", "stays", None, None);
        social.show_liked.insert("gone".into());
        social.liked.insert("gone".into(), Vec::new());
        social.erase(&["gone".into()], &["theirs".into()]);
        let left = serde_json::to_string(&social).unwrap();
        assert!(!left.contains("gone") && !left.contains("theirs"), "{left}");
        assert!(social.follows("stays", "other"));
        assert_eq!(social.comments["kept"].len(), 1);
        assert_eq!(social.notes["stays"].len(), 1);
    }

    #[test]
    fn a_sent_song_cannot_point_anywhere() {
        let track = Track { id: "yt:x".into(), title: "T".into(), artists: String::new(), cover: Some("javascript:1".into()), file: None };
        assert_eq!(track.checked().unwrap().cover, None);
    }
}
