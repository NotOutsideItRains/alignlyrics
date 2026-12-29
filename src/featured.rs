//! Featured artists: the owner picks them, everyone sees them.

use crate::accounts::Who;
use crate::server::{fail, App, Failure};
use axum::extract::{Extension, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use std::path::Path;
use std::sync::{Arc, Mutex};

const FILE: &str = "featured.json";
const MOST: usize = 50;

fn broken(e: impl std::fmt::Display) -> Failure {
    fail(StatusCode::INTERNAL_SERVER_ERROR, format!("Could not read or keep the featured artists: {e}"))
}

fn read(folder: &Path) -> Result<Vec<String>, Failure> {
    match std::fs::read_to_string(folder.join(FILE)) {
        // A damaged file stops here, so it is never written over.
        Ok(text) => serde_json::from_str(&text).map_err(broken),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(broken(e)),
    }
}

#[derive(Deserialize)]
struct Choice {
    name: String,
    on: bool,
}

async fn list(State(app): State<Arc<App>>) -> Result<Json<Vec<String>>, Failure> {
    read(&app.accounts.folder).map(Json)
}

async fn choose(State(app): State<Arc<App>>, Extension(who): Extension<Who>, Json(wanted): Json<Choice>) -> Result<Json<Vec<String>>, Failure> {
    who.only_owner()?;
    let name = wanted.name.trim().to_string();
    if name.is_empty() || name.chars().count() > 120 {
        return Err(fail(StatusCode::BAD_REQUEST, "That isn't an artist's name."));
    }
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let folder = &app.accounts.folder;
    let mut names = read(folder)?;
    let same = name.to_lowercase();
    names.retain(|n| n.to_lowercase() != same);
    if wanted.on {
        if names.len() >= MOST {
            return Err(fail(StatusCode::BAD_REQUEST, format!("{MOST} artists are featured already.")));
        }
        names.push(name);
    }
    let part = folder.join("featured.json.part");
    std::fs::create_dir_all(folder)
        .and_then(|()| std::fs::write(&part, serde_json::to_vec(&names)?))
        .and_then(|()| std::fs::rename(&part, folder.join(FILE)))
        .map_err(broken)?;
    Ok(Json(names))
}

pub(crate) fn routes() -> Router<Arc<App>> {
    Router::new().route("/api/featured", get(list).put(choose))
}
