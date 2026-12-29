//! The computers an account lends. Each is set up on the computer itself, which gets a key of its
//! own for taking work. After that its switch can be turned from any device.
use super::{fail, hashed, random, session_of, Accounts, Who};
use crate::server::{App, Failure};
use axum::{
    extract::{Path as UrlPath, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post, put},
    Extension, Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;

/// The cookie a lending computer signs its requests with.
pub(crate) const DEVICE: &str = "al_pc";
const MOST: usize = 20;
/// The most jobs one computer can be set to.
pub(crate) const MOST_TASKS: usize = 8;

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Computer {
    pub id: String,
    pub account: String,
    /// What its owner calls it. Nobody else is told.
    pub name: String,
    /// The hash of its key.
    token: String,
    /// The hash of the sign-in it was set up with, ended when the computer is removed.
    session: String,
    pub on: bool,
    pub specs: bool,
    /// Jobs at once, or 0 for what its benchmark found best.
    pub tasks: usize,
    /// How long the benchmark's sample took, once it has run.
    #[serde(default)]
    pub seconds: Option<f64>,
    /// Seconds a piece of a song has been taking it, from the jobs it has done.
    #[serde(default)]
    pub pace: Option<f64>,
}

fn named(typed: &str) -> String {
    let name: String = typed.chars().filter(|c| !c.is_control()).take(40).collect();
    match name.trim() {
        "" => "Computer".into(),
        name => name.to_string(),
    }
}

impl Accounts {
    /// The computer whose key this is.
    pub(crate) fn computer_of(&self, token: &str) -> Option<Computer> {
        let token = hashed(token);
        self.data().computers.iter().find(|c| c.token == token).cloned()
    }

    pub(crate) fn computers(&self, account: &str) -> Vec<Computer> {
        self.data().computers.iter().filter(|c| c.account == account).cloned().collect()
    }

    /// Removes an account's computers, except any set up with the sign-in given.
    pub(super) fn forget_computers(&self, account: &str, keep: Option<&str>) {
        let keep = keep.map(hashed);
        self.data().computers.retain(|c| c.account != account || Some(&c.session) == keep.as_ref());
    }

    /// Ties what is left to a new sign-in, after a password change.
    pub(super) fn keep_computers(&self, account: &str, session: &str) -> Result<(), Failure> {
        let mut data = self.data();
        data.computers.iter_mut().filter(|c| c.account == account).for_each(|c| c.session = hashed(session));
        self.keep(&data)
    }

    /// Keeps what a computer's benchmark found.
    pub(crate) fn measured(&self, id: &str, seconds: f64) {
        let mut data = self.data();
        let Some(computer) = data.computers.iter_mut().find(|c| c.id == id && c.seconds != Some(seconds)) else { return };
        // A new benchmark says more than jobs done before it.
        (computer.seconds, computer.pace) = (Some(seconds), None);
        self.save_or_say(&data);
    }

    /// Notes how quick a job was, leaning on the latest.
    pub(crate) fn paced(&self, id: &str, pace: f64) {
        let mut data = self.data();
        let Some(computer) = data.computers.iter_mut().find(|c| c.id == id) else { return };
        computer.pace = Some(computer.pace.map_or(pace, |was| (was + pace) / 2.0));
        self.save_or_say(&data);
    }

    /// The account and computer ids of an account's computers and its bots'.
    pub(super) fn family_computers(&self, account: &str) -> Vec<(String, String)> {
        let data = self.data();
        let family = data.family(account);
        data.computers.iter().filter(|c| family.contains(&c.account)).map(|c| (c.account.clone(), c.id.clone())).collect()
    }

    /// Adds a computer and gives its id and key.
    fn add_computer(&self, account: &str, name: &str, session: &str) -> Result<(String, String), Failure> {
        let (id, token) = (random(8)?, random(32)?);
        let mut data = self.data();
        data.still_signed_in(session)?;
        if data.computers.iter().filter(|c| c.account == account).count() >= MOST {
            return Err(fail(StatusCode::CONFLICT, "That's a lot of computers. Remove one first."));
        }
        data.computers.push(Computer {
            id: id.clone(),
            account: account.into(),
            name: named(name),
            token: hashed(&token),
            session: hashed(session),
            on: false,
            specs: false,
            tasks: 0,
            pace: None,
            seconds: None,
        });
        self.keep(&data)?;
        Ok((id, token))
    }
}

async fn list(State(app): State<Arc<App>>, Extension(who): Extension<Who>) -> Json<Value> {
    let shown = app.accounts.computers(&who.id).into_iter().map(|c| {
        let (online, working) = app.work.computer(&c.account, &c.id);
        json!({ "id": c.id, "name": c.name, "on": c.on, "specs": c.specs, "tasks": c.tasks, "seconds": c.seconds, "online": online, "working": working, "video": app.work.films(&c.id) })
    });
    let shown: Vec<Value> = shown.collect();
    Json(json!({ "computers": shown, "outdated": app.work.outdated(&who.id) }))
}

#[derive(Deserialize)]
struct Named {
    name: String,
}

/// Asked by the helper on the computer being set up.
async fn add(State(app): State<Arc<App>>, Extension(who): Extension<Who>, headers: HeaderMap, Json(wanted): Json<Named>) -> Result<Json<Value>, Failure> {
    // A bot has no sign-in to end when its computer is removed.
    let session = match app.accounts.is_bot(&who.id) {
        true => String::new(),
        false => session_of(&headers).ok_or_else(|| fail(StatusCode::UNAUTHORIZED, "Sign in again."))?,
    };
    let (id, token) = app.accounts.add_computer(&who.id, &wanted.name, &session)?;
    crate::say!("A computer was set up for lending by {}", app.accounts.public(&who.id).map_or_else(|| "someone".into(), |p| p.said()));
    Ok(Json(json!({ "id": id, "token": token })))
}

#[derive(Deserialize)]
struct Wanted {
    name: String,
    on: bool,
    specs: bool,
    tasks: usize,
}

async fn change(State(app): State<Arc<App>>, Extension(who): Extension<Who>, UrlPath(id): UrlPath<String>, Json(wanted): Json<Wanted>) -> Result<StatusCode, Failure> {
    let was = {
        let mut data = app.accounts.data();
        let computer = data.computers.iter_mut().find(|c| c.id == id && c.account == who.id);
        let computer = computer.ok_or_else(|| fail(StatusCode::NOT_FOUND, "No such computer."))?;
        let was = computer.on;
        (computer.name, computer.on, computer.specs, computer.tasks) = (named(&wanted.name), wanted.on, wanted.specs, wanted.tasks.min(MOST_TASKS));
        app.accounts.keep(&data)?;
        was
    };
    if was != wanted.on {
        let by = app.accounts.public(&who.id).map_or_else(|| "someone".into(), |p| p.said());
        crate::say!("{by} switched lending {} for one of their computers", if wanted.on { "on" } else { "off" });
    }
    if !wanted.on {
        app.work.release(&who.id, &id);
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Said by the page on a computer's own helper, so removing it ends the sign-in used there now.
async fn here(State(app): State<Arc<App>>, Extension(who): Extension<Who>, UrlPath(id): UrlPath<String>, headers: HeaderMap) -> Result<StatusCode, Failure> {
    let session = session_of(&headers).map(|s| hashed(&s)).ok_or_else(|| fail(StatusCode::UNAUTHORIZED, "Sign in again."))?;
    let mut data = app.accounts.data();
    let computer = data.computers.iter_mut().find(|c| c.id == id && c.account == who.id);
    let computer = computer.ok_or_else(|| fail(StatusCode::NOT_FOUND, "No such computer."))?;
    if computer.session != session {
        computer.session = session;
        app.accounts.keep(&data)?;
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn remove(State(app): State<Arc<App>>, Extension(who): Extension<Who>, UrlPath(id): UrlPath<String>) -> Result<StatusCode, Failure> {
    {
        let mut data = app.accounts.data();
        let found = data.computers.iter().position(|c| c.id == id && c.account == who.id);
        let computer = data.computers.remove(found.ok_or_else(|| fail(StatusCode::NOT_FOUND, "No such computer."))?);
        data.sessions.remove(&computer.session);
        app.accounts.keep(&data)?;
    }
    app.work.release(&who.id, &id);
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn routes() -> Router<Arc<App>> {
    Router::new().route("/api/computers", get(list).post(add)).route("/api/computers/{id}", put(change).delete(remove)).route("/api/computers/{id}/here", post(here))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_computer_is_known_by_its_key_alone() {
        let folder = std::env::temp_dir().join(format!("alignlyrics-computers-{}", std::process::id()));
        let accounts = Accounts::open(&folder).unwrap();
        let (id, token) = accounts.add_computer("owner", "  Desk ", "").unwrap();
        assert_eq!(accounts.computer_of(&token).map(|c| (c.id, c.name, c.on)), Some((id, "Desk".into(), false)));
        assert!(accounts.computer_of("something else").is_none());
        let _ = std::fs::remove_dir_all(folder);
    }
}
