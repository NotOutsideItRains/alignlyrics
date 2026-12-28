//! For You and profiles: the videos people chose to share with everyone signed in here.
//!
//! What someone has watched is kept in their own `feed.json` and only used to order their feed.
use crate::accounts::{Public, Who};
use crate::exports::{self, Video};
use crate::social;
use crate::server::{blocking, fail, App, Failure};
use axum::{
    extract::{Path as UrlPath, Query, State},
    http::StatusCode,
    routing::{get, post, put},
    Extension, Json, Router,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

const MOST_SHOWN: usize = 100;

/// A video as one account sees it. Who else liked it is only a number.
#[derive(Serialize)]
pub(crate) struct Shown {
    id: String,
    title: String,
    format: String,
    made: u64,
    size: u64,
    song: String,
    shared: bool,
    mine: bool,
    liked: bool,
    likes: usize,
    comments: usize,
    /// Whether you follow whoever made it.
    followed: bool,
    /// Whether it has a public link. Said only to its maker and the owner.
    linked: bool,
    /// None when the account that made it has been removed.
    by: Option<Public>,
}

pub(crate) fn shown(app: &App, who: &Who, videos: Vec<Video>) -> Vec<Shown> {
    let mut people: HashMap<String, Option<Public>> = HashMap::new();
    // Without it the videos are still worth showing.
    let social = social::read(app).unwrap_or_default();
    videos
        .into_iter()
        .map(|v| Shown {
            by: people.entry(v.by.clone()).or_insert_with(|| app.accounts.public(&v.by)).clone(),
            mine: v.by == who.id,
            liked: v.likes.contains(&who.id),
            likes: v.likes.len(),
            comments: social.comments_on(&v.id),
            followed: social.follows(&who.id, &v.by),
            linked: v.public.is_some() && (v.by == who.id || who.owner()),
            id: v.id,
            title: v.title,
            format: v.format,
            made: v.made,
            size: v.size,
            song: v.song,
            shared: v.shared,
        })
        .collect()
}

/// How often this account has watched each video.
#[derive(Default, Serialize, Deserialize)]
struct Watched {
    #[serde(default)]
    seen: HashMap<String, u32>,
}

static WRITING: Mutex<()> = Mutex::new(());

fn watched_file(app: &App, who: &Who) -> PathBuf {
    app.accounts.home(&who.id).join("feed.json")
}

fn watched(app: &App, who: &Who) -> Watched {
    let text = std::fs::read_to_string(watched_file(app, who)).ok();
    text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// The part before " - " in "Artist - Title".
fn artist(title: &str) -> Option<String> {
    title.split_once(" - ").map(|(artist, _)| artist.trim().to_lowercase())
}

/// Unwatched first; then artists and people you have liked, what others liked, and what is new.
/// The maker's own come a little lower, so other people's aren't buried under them.
fn order(videos: &mut [Video], me: &str, seen: &HashMap<String, u32>) {
    let liked: Vec<&Video> = videos.iter().filter(|v| v.likes.iter().any(|a| a == me)).collect();
    let artists: HashSet<String> = liked.iter().filter_map(|v| artist(&v.title)).collect();
    let makers: HashSet<String> = liked.iter().map(|v| v.by.clone()).filter(|by| by != me).collect();
    let newest = videos.iter().map(|v| v.made).max().unwrap_or(0);
    videos.sort_by_cached_key(|v| {
        let age_days = (newest - v.made) as f64 / 86_400.0;
        let mut score = 3.0 / (1.0 + age_days / 3.0);
        if artist(&v.title).is_some_and(|a| artists.contains(&a)) {
            score += 2.0;
        }
        if makers.contains(&v.by) {
            score += 1.0;
        }
        score += (v.likes.len() as f64).ln_1p();
        if v.by == me {
            score -= 1.0;
        }
        score -= 10.0 * f64::from(seen.get(&v.id).copied().unwrap_or(0).min(20));
        std::cmp::Reverse((score * 1000.0) as i64)
    });
}

#[derive(Deserialize)]
struct Which {
    /// Only what the people you follow shared.
    following: Option<String>,
    /// One video, for a notification about it.
    video: Option<String>,
}

/// Shared videos and your own, in the order picked for you.
async fn feed(
    State(app): State<Arc<App>>,
    Extension(who): Extension<Who>,
    Query(which): Query<Which>,
) -> Result<Json<Vec<Shown>>, Failure> {
    blocking(move || {
        let mut videos = exports::all(&app.folder);
        videos.retain(|v| (v.shared || v.by == who.id) && app.accounts.public(&v.by).is_some());
        if which.following.is_some() {
            let social = social::read(&app)?;
            videos.retain(|v| social.follows(&who.id, &v.by));
        }
        if let Some(id) = &which.video {
            videos.retain(|v| &v.id == id);
        }
        order(&mut videos, &who.id, &watched(&app, &who).seen);
        videos.truncate(MOST_SHOWN);
        Ok(Json(shown(&app, &who, videos)))
    })
    .await
}

#[derive(Serialize)]
struct Page {
    person: Public,
    #[serde(flatten)]
    standing: social::Standing,
    me: bool,
    likes: usize,
    videos: Vec<Shown>,
    /// Computer time lent and used, when the viewer may see it.
    sharing: Option<crate::accounts::sharing::Sharing>,
}

/// Someone's profile: who they are and what they shared. Your own also lists what you haven't.
async fn person(State(app): State<Arc<App>>, Extension(who): Extension<Who>, UrlPath(id): UrlPath<String>) -> Result<Json<Page>, Failure> {
    blocking(move || {
        let person = app.accounts.public(&id).ok_or_else(|| fail(StatusCode::NOT_FOUND, "No such profile."))?;
        let me = id == who.id;
        let videos: Vec<Video> = exports::all(&app.folder).into_iter().filter(|v| v.by == id && (me || v.shared)).collect();
        let likes = videos.iter().map(|v| v.likes.len()).sum();
        let standing = social::standing(&app, &who, &id)?;
        let sharing = app.accounts.sharing_seen(&id, &who.id);
        Ok(Json(Page { person, standing, me, likes, videos: shown(&app, &who, videos), sharing }))
    })
    .await
}

fn one(app: &App, who: &Who, video: Video) -> Result<Json<Shown>, Failure> {
    shown(app, who, vec![video]).pop().map(Json).ok_or_else(|| fail(StatusCode::NOT_FOUND, "No such video."))
}

#[derive(Deserialize)]
struct Choice {
    on: bool,
}

/// Shares a video with everyone, or takes it back. Nobody can do this for its maker, the owner included.
async fn share(
    State(app): State<Arc<App>>,
    Extension(who): Extension<Who>,
    UrlPath(id): UrlPath<String>,
    Json(choice): Json<Choice>,
) -> Result<Json<Shown>, Failure> {
    blocking(move || {
        let video = exports::edit(&app.folder, &id, |v| {
            if v.by != who.id {
                return Err(fail(StatusCode::FORBIDDEN, "Only the person who made a video can share it."));
            }
            v.shared = choice.on;
            Ok(())
        })?;
        one(&app, &who, video)
    })
    .await
}

async fn like(
    State(app): State<Arc<App>>,
    Extension(who): Extension<Who>,
    UrlPath(id): UrlPath<String>,
    Json(choice): Json<Choice>,
) -> Result<Json<Shown>, Failure> {
    blocking(move || {
        let video = exports::edit(&app.folder, &id, |v| {
            if !v.open_to(&who) {
                return Err(fail(StatusCode::NOT_FOUND, "No such video."));
            }
            v.likes.retain(|a| a != &who.id);
            if choice.on {
                v.likes.push(who.id.clone());
            }
            Ok(())
        })?;
        if choice.on {
            social::liked_video(&app, &who, &video)?;
        }
        one(&app, &who, video)
    })
    .await
}

async fn seen(State(app): State<Arc<App>>, Extension(who): Extension<Who>, UrlPath(id): UrlPath<String>) -> Result<StatusCode, Failure> {
    blocking(move || {
        let _one = WRITING.lock().unwrap_or_else(|e| e.into_inner());
        let there: HashSet<String> = exports::all(&app.folder).into_iter().filter(|v| v.open_to(&who)).map(|v| v.id).collect();
        if !there.contains(&id) {
            return Err(fail(StatusCode::NOT_FOUND, "No such video."));
        }
        let mut watched = watched(&app, &who);
        watched.seen.retain(|id, _| there.contains(id));
        *watched.seen.entry(id).or_insert(0) += 1;
        let file = watched_file(&app, &who);
        let text = serde_json::to_string(&watched).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        std::fs::create_dir_all(app.accounts.home(&who.id))
            .and_then(|()| std::fs::write(file, text))
            .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

pub(crate) fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/api/feed", get(feed))
        .route("/api/people/{id}", get(person))
        .route("/api/videos/{id}/shared", put(share))
        .route("/api/videos/{id}/like", put(like))
        .route("/api/videos/{id}/seen", post(seen))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video(id: &str, title: &str, made: u64, by: &str, likes: &[&str]) -> Video {
        let likes = likes.iter().map(|l| l.to_string()).collect();
        Video { id: id.into(), title: title.into(), format: "story".into(), made, size: 0, by: by.into(), song: String::new(), shared: true, likes, public: None }
    }

    fn ids(videos: &[Video]) -> Vec<&str> {
        videos.iter().map(|v| v.id.as_str()).collect()
    }

    #[test]
    fn unwatched_and_liked_artists_come_first() {
        let day = 86_400;
        let mut all = vec![
            video("new", "Other - Song", 30 * day, "d", &[]),
            video("liked", "Band - One", day, "b", &["a"]),
            video("same", "Band - Two", day, "c", &[]),
        ];
        let seen = HashMap::from([("liked".to_string(), 1)]);
        order(&mut all, "a", &seen);
        assert_eq!(ids(&all), ["new", "same", "liked"]);
    }

    #[test]
    fn old_videos_belong_to_the_owner_and_stay_private() {
        let old: Video = serde_json::from_str(r#"{"id":"a1","title":"T","format":"card","made":1}"#).unwrap();
        assert_eq!(old.by, crate::accounts::OWNER);
        assert!(!old.shared);
        let member = Who { id: "m".into(), role: crate::accounts::Role::User };
        assert!(!old.open_to(&member));
    }
}
