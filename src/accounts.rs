//! Who may use the app: sign-in, one admin who manages accounts and does nothing else, profiles,
//! and the credits that pay for work on this computer.
//!
//! Everything is in `accounts.json` beside the keys, outside the songs folder. Passwords are kept
//! as Argon2 hashes and sessions as hashes of their cookies.
//!
//! The account called `owner` is the person whose computer this is. Its keys and settings are the
//! files that were there before there were accounts; everyone else's are in `people/<id>/`.
use crate::server::{blocking, fail, App, Failure};
use anyhow::{Context, Result};
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use argon2::Argon2;
use axum::{
    body::Bytes,
    extract::{ConnectInfo, DefaultBodyLimit, Path as UrlPath, State},
    http::{header, HeaderMap, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::{delete, get, post, put},
    Extension, Json, Router,
};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(crate) mod bots;
pub(crate) mod computers;
mod invites;
mod public;
pub(crate) mod sharing;

use public::Peer;

pub(crate) const OWNER: &str = "owner";
const ADMIN: &str = "admin";
pub(crate) const COOKIE: &str = "al_session";
/// How long a sign-in lasts.
const SESSION: u64 = 180 * 24 * 60 * 60;
const SHORTEST: usize = 8;
const MOST_PICTURE: usize = 1024 * 1024;
/// What can be sent before signing in: a name, a password and a code.
pub(crate) const MOST_FORM: usize = 16 * 1024;
const LONGEST: usize = 200;
const MOST_ACCOUNTS: usize = 100;
const MOST_CREDITS: u32 = 1_000_000;

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Role {
    Admin,
    User,
}

#[derive(Clone, Serialize, Deserialize)]
struct Account {
    id: String,
    username: String,
    name: String,
    #[serde(default)]
    about: String,
    role: Role,
    password: String,
    /// None is unlimited.
    credits: Option<u32>,
    /// When the picture was last changed, for its address. None without one.
    #[serde(default)]
    picture: Option<u64>,
    /// The account whose invite made this one.
    #[serde(default)]
    invited_by: Option<String>,
    /// Set for a bot, which has no password and is run by its key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bot: Option<bots::Bot>,
}

/// What each kind of work costs.
#[derive(Clone, Copy, Serialize, Deserialize, Debug)]
#[serde(default)]
pub(crate) struct Prices {
    pub sync: u32,
    pub karaoke: u32,
    pub video: u32,
    /// What an invited person starts with.
    pub welcome: u32,
    /// What lending a PC earns, for each job it finishes.
    pub reward: u32,
    /// How many megabytes of songs a member may add.
    pub storage: u32,
}

impl Default for Prices {
    fn default() -> Self {
        Prices { sync: 10, karaoke: 5, video: 10, welcome: 0, reward: 5, storage: 500 }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Work {
    Sync,
    Karaoke,
    Video,
}

#[derive(Serialize, Deserialize)]
struct Session {
    account: String,
    until: u64,
}

/// Credits taken for work that hasn't ended yet.
#[derive(Serialize, Deserialize)]
struct Pending {
    id: u64,
    account: String,
    amount: u32,
}

#[derive(Default, Serialize, Deserialize)]
struct Data {
    #[serde(default)]
    accounts: Vec<Account>,
    #[serde(default)]
    sessions: HashMap<String, Session>,
    #[serde(default)]
    prices: Prices,
    #[serde(default)]
    pending: Vec<Pending>,
    #[serde(default)]
    last_charge: u64,
    #[serde(default)]
    invites: Vec<invites::Invite>,
    #[serde(default)]
    links: Vec<invites::Link>,
    /// Where the page is reached from the internet.
    #[serde(default)]
    public: Option<String>,
    /// A tunnel on another machine at home, believed about who its visitors are.
    #[serde(default)]
    tunnel: Option<IpAddr>,
    /// The owner switched off AI work on this computer.
    #[serde(default)]
    server_ai_off: bool,
    #[serde(default)]
    computers: Vec<computers::Computer>,
    /// Computer time lent and used, by account.
    #[serde(default)]
    sharing: HashMap<String, sharing::Sharing>,
}

impl Data {
    fn account(&mut self, id: &str) -> Option<&mut Account> {
        self.accounts.iter_mut().find(|a| a.id == id)
    }

    fn name_of(&self, id: &Option<String>) -> Option<String> {
        let id = id.as_ref()?;
        self.accounts.iter().find(|a| a.id == *id).map(|a| a.name.clone())
    }

    /// Takes accounts out of everything kept with them, giving the computers they had.
    fn forget(&mut self, gone: &[String]) -> Vec<(String, String)> {
        let computers = self.computers.iter().filter(|c| gone.contains(&c.account)).map(|c| (c.account.clone(), c.id.clone())).collect();
        self.accounts.retain(|a| !gone.contains(&a.id));
        self.sessions.retain(|_, s| !gone.contains(&s.account));
        self.computers.retain(|c| !gone.contains(&c.account));
        self.pending.retain(|p| !gone.contains(&p.account));
        self.sharing.retain(|id, _| !gone.contains(id));
        for account in &mut self.accounts {
            if account.invited_by.as_ref().is_some_and(|by| gone.contains(by)) {
                account.invited_by = None;
            }
        }
        self.forget_invites(gone);
        computers
    }

    fn refund(&mut self, charge: u64) -> bool {
        let Some(at) = self.pending.iter().position(|p| p.id == charge) else { return false };
        let taken = self.pending.remove(at);
        if let Some(credits) = self.account(&taken.account).and_then(|a| a.credits.as_mut()) {
            *credits = credits.saturating_add(taken.amount).min(MOST_CREDITS);
        }
        true
    }
}

/// The signed-in person a request comes from.
#[derive(Clone, Debug)]
pub(crate) struct Who {
    pub id: String,
    pub role: Role,
}

impl Who {
    pub fn owner(&self) -> bool {
        self.id == OWNER
    }

    /// Refuses what only the person whose computer this is may do.
    pub fn only_owner(&self) -> Result<(), Failure> {
        self.owner()
            .then_some(())
            .ok_or_else(|| fail(StatusCode::FORBIDDEN, "Only the person whose computer this is can do that."))
    }
}

pub(crate) struct Accounts {
    /// The folder for keys and settings.
    pub folder: PathBuf,
    data: Mutex<Data>,
    /// Wrong passwords in a row for a username, and when the last one was.
    /// Set while there are no accounts and another device may make them.
    setup_code: Mutex<Option<String>>,
    wrong: Mutex<HashMap<String, (u32, Instant)>>,
}

/// Credits taken for one piece of work. They go back unless the work is kept.
pub(crate) struct Charge {
    accounts: Arc<Accounts>,
    id: u64,
}

impl Charge {
    /// The work was done, so the credits are spent.
    pub fn keep(&self) {
        let mut data = self.accounts.data();
        data.pending.retain(|p| p.id != self.id);
        self.accounts.save_or_say(&data);
    }

    pub fn refund(&self) {
        let mut data = self.accounts.data();
        if data.refund(self.id) {
            self.accounts.save_or_say(&data);
        }
    }
}

impl Drop for Charge {
    fn drop(&mut self) {
        self.refund();
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn random(length: usize) -> Result<String, Failure> {
    let mut bytes = vec![0u8; length];
    getrandom::fill(&mut bytes).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(hex(&bytes))
}

fn hashed(token: &str) -> String {
    hex(&Sha1::digest(token.as_bytes()))
}

fn bad(message: impl ToString) -> Failure {
    fail(StatusCode::BAD_REQUEST, message)
}

fn hash(password: &str) -> Result<String, Failure> {
    if password.chars().count() < SHORTEST || password.len() > LONGEST {
        return Err(bad(format!("A password needs at least {SHORTEST} characters.")));
    }
    Argon2::default()
        .hash_password(password.as_bytes())
        .map(|hash| hash.to_string())
        .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("Could not keep the password: {e}")))
}

fn matches(password: &str, hash: &str) -> bool {
    Argon2::default().verify_password(password.as_bytes(), hash).is_ok()
}

fn username(text: &str) -> Result<String, Failure> {
    let name = text.trim().to_lowercase();
    let fine = (2..=32).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
    fine.then_some(name).ok_or_else(|| bad("A username is 2 to 32 letters, numbers, dots, dashes or underscores."))
}

/// One line of at most `most` characters.
fn line(text: &str, most: usize) -> String {
    text.chars().filter(|c| !c.is_control()).take(most).collect::<String>().trim().to_string()
}

fn shown_name(text: &str, username: &str) -> String {
    let name = line(text, 40);
    if name.is_empty() {
        username.to_string()
    } else {
        name
    }
}

impl Accounts {
    /// Reads the accounts, and gives back the credits of work that was cut short.
    pub fn open(folder: &Path) -> Result<Arc<Accounts>> {
        let file = folder.join("accounts.json");
        let mut data: Data = match std::fs::read_to_string(&file) {
            // A file that can't be read must stop the app: starting over would let anyone set up.
            Ok(text) => serde_json::from_str(&text).with_context(|| format!("{} is damaged.", file.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Data::default(),
            Err(e) => return Err(e).with_context(|| format!("Could not read {}", file.display())),
        };
        let cut: Vec<u64> = data.pending.iter().map(|p| p.id).collect();
        for charge in &cut {
            data.refund(*charge);
        }
        let accounts = Accounts { folder: folder.into(), data: Mutex::new(data), wrong: Mutex::default(), setup_code: Mutex::default() };
        if !cut.is_empty() {
            accounts.save(&accounts.data())?;
        }
        Ok(Arc::new(accounts))
    }

    fn data(&self) -> MutexGuard<'_, Data> {
        self.data.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn save(&self, data: &Data) -> Result<()> {
        std::fs::create_dir_all(&self.folder)?;
        let file = self.folder.join("accounts.json");
        let part = self.folder.join("accounts.json.part");
        std::fs::write(&part, serde_json::to_vec_pretty(data)?)?;
        std::fs::rename(&part, &file).with_context(|| format!("Could not write {}", file.display()))
    }

    fn save_or_say(&self, data: &Data) {
        if let Err(e) = self.save(data) {
            crate::say!("{e:#}");
        }
    }

    fn keep(&self, data: &Data) -> Result<(), Failure> {
        self.save(data).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("Could not save: {e:#}")))
    }

    /// Where an account's own keys and settings are.
    pub fn home(&self, id: &str) -> PathBuf {
        if id == OWNER {
            self.folder.clone()
        } else {
            self.folder.join("people").join(id)
        }
    }

    fn picture_file(&self, id: &str) -> PathBuf {
        self.folder.join("pictures").join(format!("{id}.jpg"))
    }

    /// What anyone signed in may see of an account. The admin has no public side.
    pub(crate) fn public(&self, id: &str) -> Option<Public> {
        let data = self.data();
        let a = data.accounts.iter().find(|a| a.id == id && a.role == Role::User)?;
        let picture = self.profile(&data, a).picture;
        let bot = data.seen_bot(a);
        Some(Public { id: a.id.clone(), name: a.name.clone(), about: a.about.clone(), picture, invited_by: data.name_of(&a.invited_by), bot })
    }

    /// Every account with a public side, by name.
    pub(crate) fn everyone(&self) -> Vec<Public> {
        let ids: Vec<String> = self.data().accounts.iter().map(|a| a.id.clone()).collect();
        let mut all: Vec<Public> = ids.iter().filter_map(|id| self.public(id)).collect();
        all.sort_by_key(|p| p.name.to_lowercase());
        all
    }

    pub(crate) fn drop_picture_of(&self, id: &str) {
        let _ = std::fs::remove_file(self.picture_file(id));
    }

    fn set_up(&self) -> bool {
        !self.data().accounts.is_empty()
    }

    /// Who a session's cookie belongs to.
    pub fn who(&self, token: &str) -> Option<Who> {
        let mut data = self.data();
        let session = data.sessions.get(&hashed(token)).filter(|s| s.until > now())?;
        let id = session.account.clone();
        data.account(&id).map(|a| Who { id: a.id.clone(), role: a.role })
    }

    /// Signs an account in, giving the new cookie's value.
    pub fn sign_in(&self, id: &str) -> Result<String, Failure> {
        self.sign_in_with(id, None)
    }

    /// Signs in only while the password is still the one that was checked, which takes long
    /// enough for it to be reset meanwhile.
    fn sign_in_with(&self, id: &str, checked: Option<&str>) -> Result<String, Failure> {
        let token = random(32)?;
        let mut data = self.data();
        if checked.is_some_and(|hash| data.account(id).is_none_or(|a| a.password != hash)) {
            return Err(fail(StatusCode::UNAUTHORIZED, "Wrong username or password."));
        }
        let now = now();
        data.sessions.retain(|_, s| s.until > now);
        data.sessions.insert(hashed(&token), Session { account: id.to_string(), until: now + SESSION });
        self.keep(&data)?;
        Ok(token)
    }

    /// Takes the price of a piece of work, when the account pays for it.
    pub fn charge(self: &Arc<Self>, who: &Who, work: Work) -> Result<Option<Arc<Charge>>, Failure> {
        let mut data = self.data();
        let amount = match work {
            Work::Sync => data.prices.sync,
            Work::Karaoke => data.prices.karaoke,
            Work::Video => data.prices.video,
        };
        let account = data.account(&who.id).ok_or_else(|| fail(StatusCode::UNAUTHORIZED, "Sign in again."))?;
        let Some(credits) = account.credits.filter(|_| amount > 0) else { return Ok(None) };
        let left = credits.checked_sub(amount).ok_or_else(|| {
            fail(StatusCode::PAYMENT_REQUIRED, format!("Not enough credits: this costs {amount} and you have {credits}."))
        })?;
        account.credits = Some(left);
        data.last_charge += 1;
        let id = data.last_charge;
        data.pending.push(Pending { id, account: who.id.clone(), amount });
        self.keep(&data)?;
        Ok(Some(Arc::new(Charge { accounts: self.clone(), id })))
    }

    /// Whether timing lyrics and separating vocals may be done on this computer.
    pub(crate) fn server_ai(&self) -> bool {
        !self.data().server_ai_off
    }

    /// The owner's switch for AI work on this computer.
    pub(crate) fn set_server_ai(&self, on: bool) -> Result<()> {
        let mut data = self.data();
        data.server_ai_off = !on;
        self.save(&data)
    }

    /// A new code for setting the first accounts up from another device, when there are none yet.
    pub(crate) fn new_setup_code(&self) -> Result<Option<String>> {
        if self.set_up() {
            return Ok(None);
        }
        // No letters or digits that are read as one another.
        const LETTERS: &[u8] = b"23456789ABCDEFGHJKMNPQRSTUVWXYZ";
        let mut random = [0u8; 8];
        getrandom::fill(&mut random).map_err(|e| anyhow::anyhow!("No randomness for the setup code: {e}"))?;
        let mut code: String = random.iter().map(|b| LETTERS[usize::from(*b) % LETTERS.len()] as char).collect();
        code.insert(4, '-');
        *self.setup_code.lock().unwrap_or_else(|e| e.into_inner()) = Some(code.clone());
        Ok(Some(code))
    }

    fn takes_setup_code(&self, typed: &str) -> bool {
        let plain = |code: &str| code.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_uppercase();
        let code = self.setup_code.lock().unwrap_or_else(|e| e.into_inner());
        code.as_deref().is_some_and(|code| plain(code) == plain(typed))
    }

    /// Whether the account could pay for this on top of what it already has waiting.
    pub(crate) fn can_pay(&self, who: &Who, work: Work, waiting: &[Work]) -> Result<(), Failure> {
        let mut data = self.data();
        let prices = data.prices;
        let price = |w: &Work| match w {
            Work::Sync => u64::from(prices.sync),
            Work::Karaoke => u64::from(prices.karaoke),
            Work::Video => u64::from(prices.video),
        };
        let owed: u64 = waiting.iter().map(price).sum::<u64>() + price(&work);
        let account = data.account(&who.id).ok_or_else(|| fail(StatusCode::UNAUTHORIZED, "Sign in again."))?;
        match account.credits {
            Some(credits) if owed > u64::from(credits) => Err(fail(StatusCode::PAYMENT_REQUIRED, format!("Not enough credits: this needs {owed} and you have {credits}."))),
            _ => Ok(()),
        }
    }

    /// Credits for work a lent PC finished for someone else.
    pub(crate) fn reward(&self, id: &str) {
        let mut data = self.data();
        let reward = data.prices.reward;
        if let Some(credits) = data.account(id).and_then(|a| a.credits.as_mut()) {
            *credits = credits.saturating_add(reward).min(MOST_CREDITS);
            self.save_or_say(&data);
        }
    }

    /// The most bytes of songs a member may add.
    pub(crate) fn storage(&self) -> u64 {
        u64::from(self.data().prices.storage) << 20
    }

    fn profile(&self, data: &Data, a: &Account) -> Profile {
        Profile {
            id: a.id.clone(),
            username: a.username.clone(),
            name: a.name.clone(),
            about: a.about.clone(),
            role: a.role,
            owner: a.id == OWNER,
            credits: a.credits,
            picture: a.picture.map(|at| format!("/api/account/picture/{}?v={at}", a.id)),
            invited_by: data.name_of(&a.invited_by),
            bot: data.seen_bot(a),
        }
    }

    /// The first two accounts: the admin, and the person whose computer this is.
    pub fn first(&self, admin: &New, owner: &New) -> Result<(), Failure> {
        let account = |id: &str, role, new: &New, credits| -> Result<Account, Failure> {
            let username = username(&new.username)?;
            let name = shown_name(&new.name, &username);
            Ok(Account { id: id.into(), name, username, about: String::new(), role, password: hash(&new.password)?, credits, picture: None, invited_by: None, bot: None })
        };
        let admin = account(ADMIN, Role::Admin, admin, Some(0))?;
        let owner = account(OWNER, Role::User, owner, None)?;
        if admin.username == owner.username {
            return Err(bad("The admin and your own account need different usernames."));
        }
        let mut data = self.data();
        if !data.accounts.is_empty() {
            return Err(fail(StatusCode::CONFLICT, "The accounts are already set up."));
        }
        data.accounts = vec![admin, owner];
        self.keep(&data)
    }

    /// Changes a password from the computer itself, for one that was forgotten.
    pub fn reset_password(&self, name: &str, password: &str) -> Result<()> {
        let password = hash(password).map_err(|(_, e)| anyhow::anyhow!(e))?;
        let mut data = self.data();
        let account = data.accounts.iter_mut().find(|a| a.username == name.trim().to_lowercase()).context("No such account.")?;
        anyhow::ensure!(account.bot.is_none(), "That is a bot. It has a key, not a password.");
        account.password = password;
        let id = account.id.clone();
        data.sessions.retain(|_, s| s.account != id);
        data.computers.retain(|c| c.account != id);
        data.revoke_bots(&id);
        data.drop_invites(&id);
        self.save(&data)
    }
}

impl Data {
    /// A request can be held open while its sign-in is ended: this is asked again, under the
    /// same lock, before anything that would outlast it is made. Empty for a bot's key.
    fn still_signed_in(&self, token: &str) -> Result<(), Failure> {
        (token.is_empty() || self.sessions.contains_key(&hashed(token)))
            .then_some(())
            .ok_or_else(|| fail(StatusCode::UNAUTHORIZED, "Sign in again."))
    }
}

impl App {
    /// Takes back the work of any of these computers that has since been removed.
    fn release_gone(&self, computers: Vec<(String, String)>) {
        let kept: Vec<String> = self.accounts.data().computers.iter().map(|c| c.id.clone()).collect();
        for (account, id) in computers.iter().filter(|(_, id)| !kept.contains(id)) {
            self.work.release(account, id);
        }
    }
}

#[derive(Serialize)]
pub(crate) struct Profile {
    id: String,
    username: String,
    name: String,
    about: String,
    role: Role,
    owner: bool,
    credits: Option<u32>,
    picture: Option<String>,
    invited_by: Option<String>,
    bot: Option<bots::Seen>,
}

/// No username, which is half of a sign-in, and no credits.
#[derive(Clone, Serialize)]
pub(crate) struct Public {
    pub id: String,
    pub name: String,
    pub about: String,
    pub picture: Option<String>,
    pub invited_by: Option<String>,
    pub bot: Option<bots::Seen>,
}

impl Public {
    /// The name as it is written where there is no room for a label beside it.
    pub(crate) fn said(&self) -> String {
        match self.bot {
            Some(_) => format!("{} [BOT]", self.name),
            None => self.name.clone(),
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct New {
    pub username: String,
    #[serde(default)]
    pub name: String,
    pub password: String,
}

fn token_of(headers: &HeaderMap, name: &str) -> Option<String> {
    let cookies = headers.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok());
    cookies
        .flat_map(|v| v.split(';'))
        .filter_map(|part| part.trim().split_once('='))
        .find(|(n, _)| *n == name)
        .map(|(_, v)| v.to_string())
}

pub(crate) fn session_of(headers: &HeaderMap) -> Option<String> {
    token_of(headers, COOKIE)
}

pub(crate) fn cookie_of(headers: &HeaderMap, name: &str) -> Option<String> {
    token_of(headers, name)
}

/// The cookie for a new sign-in. Not marked Secure: on a home network the page is plain http.
fn cookie(token: &str, seconds: u64) -> String {
    format!("{COOKIE}={token}; Path=/; Max-Age={seconds}; HttpOnly; SameSite=Strict")
}

fn signed_in(app: &App, id: &str) -> Result<Response, Failure> {
    let token = app.accounts.sign_in(id)?;
    Ok(([(header::SET_COOKIE, cookie(&token, SESSION))], StatusCode::NO_CONTENT).into_response())
}

/// Absent only in tests, which call the router without a connection.
fn from_here(peer: Option<SocketAddr>) -> bool {
    peer.is_none_or(|p| p.ip().to_canonical().is_loopback())
}

#[derive(Serialize)]
struct Seen {
    /// Whether the first accounts have been made.
    set_up: bool,
    /// Whether this is the computer the app runs on, where they can be.
    here: bool,
    me: Option<Profile>,
    prices: Prices,
    /// The address on the internet, told only to the owner, who sets it.
    public: Option<String>,
    /// The trusted tunnel's address at home, also the owner's.
    tunnel: Option<IpAddr>,
    /// Whether this computer does AI work itself.
    server_ai: bool,
    /// Whether another device can set up the first accounts with a code.
    setup_code: bool,
    /// Your own sharing figures.
    sharing: Option<sharing::Sharing>,
}

async fn session(State(app): State<Arc<App>>, peer: Option<Extension<ConnectInfo<SocketAddr>>>, headers: HeaderMap) -> Json<Seen> {
    let who = session_of(&headers).and_then(|t| app.accounts.who(&t));
    let set_up = app.accounts.set_up();
    let owner = who.as_ref().is_some_and(|w| w.owner());
    let public = owner.then(|| app.accounts.public_url()).flatten();
    let tunnel = owner.then(|| app.accounts.tunnel()).flatten();
    let server_ai = app.accounts.server_ai();
    let setup_code = !set_up && app.accounts.setup_code.lock().unwrap_or_else(|e| e.into_inner()).is_some();
    let data = app.accounts.data();
    let prices = data.prices;
    let sharing = who.as_ref().and_then(|w| app.accounts.own_sharing(&data, &w.id));
    let me = who.and_then(|w| data.accounts.iter().find(|a| a.id == w.id).map(|a| app.accounts.profile(&data, a)));
    Json(Seen { set_up, here: from_here(peer.map(|Extension(p)| p.0)), me, prices, public, tunnel, server_ai, setup_code, sharing })
}

#[derive(Deserialize)]
struct Setup {
    admin: New,
    owner: New,
    /// The code the program printed, when this is sent from another device.
    #[serde(default)]
    code: String,
}

async fn setup(State(app): State<Arc<App>>, peer: Peer, headers: HeaderMap, Json(wanted): Json<Setup>) -> Result<Response, Failure> {
    // Otherwise whoever on the network got there first would own the app. From another device it
    // takes the code printed where the app runs, and never through a tunnel.
    if !from_here(peer.as_ref().map(|Extension(p)| p.0)) {
        if crate::server::FORWARDED.iter().any(|name| headers.contains_key(*name)) {
            return Err(fail(StatusCode::FORBIDDEN, "Set up the accounts from your own network."));
        }
        let counts = [public::by_address(&peer)];
        app.accounts.attempt(&counts)?;
        if !app.accounts.takes_setup_code(&wanted.code) {
            return Err(fail(StatusCode::FORBIDDEN, "That isn't the setup code AlignLyrics printed when it started."));
        }
        app.accounts.forgive(&counts);
    }
    blocking(move || {
        app.accounts.first(&wanted.admin, &wanted.owner)?;
        signed_in(&app, OWNER)
    })
    .await
}

#[derive(Deserialize)]
struct Login {
    username: String,
    password: String,
}

async fn login(State(app): State<Arc<App>>, peer: Peer, Json(wanted): Json<Login>) -> Result<Response, Failure> {
    blocking(move || {
        let name = line(&wanted.username, 32).to_lowercase();
        let counts = [public::by_name(&name, &peer), public::by_address(&peer)];
        app.accounts.attempt(&counts)?;
        let found = app.accounts.data().accounts.iter().find(|a| a.username == name && a.bot.is_none()).map(|a| (a.id.clone(), a.password.clone()));
        // A name nobody has takes as long to refuse as a wrong password, so names can't be found out.
        static NOBODY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        let nobody = NOBODY.get_or_init(|| hash("nobody's password").unwrap_or_default());
        // No password that long was ever kept, so it isn't hashed.
        let right = wanted.password.len() <= LONGEST && matches(&wanted.password, found.as_ref().map_or(nobody, |(_, hash)| hash));
        let (id, checked) = match found {
            Some(found) if right => found,
            _ => return Err(fail(StatusCode::UNAUTHORIZED, "Wrong username or password.")),
        };
        app.accounts.forgive(&counts);
        let token = app.accounts.sign_in_with(&id, Some(&checked))?;
        Ok(([(header::SET_COOKIE, cookie(&token, SESSION))], StatusCode::NO_CONTENT).into_response())
    })
    .await
}

async fn logout(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Response, Failure> {
    if let Some(token) = session_of(&headers) {
        let mut data = app.accounts.data();
        data.sessions.remove(&hashed(&token));
        app.accounts.keep(&data)?;
    }
    Ok(([(header::SET_COOKIE, cookie("", 0))], StatusCode::NO_CONTENT).into_response())
}

/// Changes the signed-in account and saves.
fn change(app: &App, id: &str, with: impl FnOnce(&mut Account)) -> Result<StatusCode, Failure> {
    let mut data = app.accounts.data();
    let account = data.account(id).ok_or_else(|| fail(StatusCode::NOT_FOUND, "No such account."))?;
    with(account);
    app.accounts.keep(&data)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Edited {
    name: String,
    #[serde(default)]
    about: String,
}

async fn edit_profile(State(app): State<Arc<App>>, Extension(who): Extension<Who>, Json(wanted): Json<Edited>) -> Result<StatusCode, Failure> {
    change(&app, &who.id, |a| {
        a.name = shown_name(&wanted.name, &a.username);
        a.about = line(&wanted.about, 160);
    })
}

#[derive(Deserialize)]
struct Passwords {
    old: String,
    new: String,
}

async fn change_password(
    State(app): State<Arc<App>>,
    Extension(who): Extension<Who>,
    headers: HeaderMap,
    Json(wanted): Json<Passwords>,
) -> Result<Response, Failure> {
    let current = session_of(&headers);
    blocking(move || {
        let old = app.accounts.data().account(&who.id).map(|a| a.password.clone()).unwrap_or_default();
        let counts = [public::by_session(&current.as_deref().map(hashed).unwrap_or_default())];
        app.accounts.attempt(&counts)?;
        if wanted.old.len() > LONGEST || !matches(&wanted.old, &old) {
            return Err(fail(StatusCode::FORBIDDEN, "That isn't your current password."));
        }
        app.accounts.forgive(&counts);
        let new = hash(&wanted.new)?;
        let computers = app.accounts.family_computers(&who.id);
        // A computer set up from the sign-in doing this stays. Any other is removed.
        app.accounts.forget_computers(&who.id, current.as_deref());
        app.accounts.data().sessions.retain(|_, s| s.account != who.id);
        change(&app, &who.id, |a| a.password = new)?;
        // Signed out everywhere else, and in again here.
        let token = app.accounts.sign_in(&who.id)?;
        app.accounts.keep_computers(&who.id, &token)?;
        // Whoever had the old password may have had the bots' keys.
        {
            let mut data = app.accounts.data();
            data.revoke_bots(&who.id);
            app.accounts.keep(&data)?;
        }
        app.release_gone(computers);
        Ok(([(header::SET_COOKIE, cookie(&token, SESSION))], StatusCode::NO_CONTENT).into_response())
    })
    .await
}

/// Takes a JPEG, which the page has already cut square and made small.
async fn set_picture(State(app): State<Arc<App>>, Extension(who): Extension<Who>, body: Bytes) -> Result<StatusCode, Failure> {
    keep_picture(&app, &who.id, &body)
}

fn keep_picture(app: &App, id: &str, body: &[u8]) -> Result<StatusCode, Failure> {
    if !body.starts_with(&[0xff, 0xd8, 0xff]) || body.len() > MOST_PICTURE {
        return Err(bad("The picture has to be a JPEG under 1 MB."));
    }
    let file = app.accounts.picture_file(id);
    std::fs::create_dir_all(app.accounts.folder.join("pictures"))
        .and_then(|()| std::fs::write(file, body))
        .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let at = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    change(app, id, |a| a.picture = Some(at))
}

async fn drop_picture(State(app): State<Arc<App>>, Extension(who): Extension<Who>) -> Result<StatusCode, Failure> {
    let _ = std::fs::remove_file(app.accounts.picture_file(&who.id));
    change(&app, &who.id, |a| a.picture = None)
}

async fn picture(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Result<Response, Failure> {
    // Only the ids of accounts are looked up, so none can point outside the folder.
    let known = app.accounts.data().account(&id).is_some();
    let bytes = known.then(|| std::fs::read(app.accounts.picture_file(&id)).ok()).flatten();
    let bytes = bytes.ok_or_else(|| fail(StatusCode::NOT_FOUND, "No picture."))?;
    let headers = [(header::CONTENT_TYPE, "image/jpeg"), (header::CACHE_CONTROL, "private, max-age=86400")];
    Ok((headers, bytes).into_response())
}

/* ---------- The admin's own ---------- */

fn only_admin(who: &Who) -> Result<(), Failure> {
    (who.role == Role::Admin)
        .then_some(())
        .ok_or_else(|| fail(StatusCode::FORBIDDEN, "Only the admin can manage accounts."))
}

#[derive(Serialize)]
struct All {
    accounts: Vec<Profile>,
    prices: Prices,
}

async fn all(State(app): State<Arc<App>>, Extension(who): Extension<Who>) -> Result<Json<All>, Failure> {
    only_admin(&who)?;
    let data = app.accounts.data();
    let accounts = data.accounts.iter().map(|a| app.accounts.profile(&data, a)).collect();
    Ok(Json(All { accounts, prices: data.prices }))
}

#[derive(Deserialize)]
struct Created {
    #[serde(flatten)]
    new: New,
    /// None is unlimited.
    credits: Option<u32>,
}

async fn create(State(app): State<Arc<App>>, Extension(who): Extension<Who>, Json(wanted): Json<Created>) -> Result<StatusCode, Failure> {
    only_admin(&who)?;
    blocking(move || {
        let username = username(&wanted.new.username)?;
        let account = Account {
            id: random(8)?,
            name: shown_name(&wanted.new.name, &username),
            username,
            about: String::new(),
            role: Role::User,
            password: hash(&wanted.new.password)?,
            credits: wanted.credits.map(|c| c.min(MOST_CREDITS)),
            picture: None,
            invited_by: None,
            bot: None,
        };
        let mut data = app.accounts.data();
        if data.accounts.iter().filter(|a| a.bot.is_none()).count() >= MOST_ACCOUNTS {
            return Err(bad("There are too many accounts."));
        }
        if data.accounts.iter().any(|a| a.username == account.username) {
            return Err(fail(StatusCode::CONFLICT, "That username is taken."));
        }
        data.accounts.push(account);
        app.accounts.keep(&data)?;
        Ok(StatusCode::CREATED)
    })
    .await
}

#[derive(Deserialize)]
struct Managed {
    /// A new password, when the old one was forgotten.
    password: Option<String>,
    /// Credits to add, or to take away when negative.
    add: Option<i64>,
    /// Switches between unlimited and counted.
    unlimited: Option<bool>,
}

async fn manage(
    State(app): State<Arc<App>>,
    Extension(who): Extension<Who>,
    UrlPath(id): UrlPath<String>,
    headers: HeaderMap,
    Json(wanted): Json<Managed>,
) -> Result<StatusCode, Failure> {
    only_admin(&who)?;
    let current = session_of(&headers).map(|token| hashed(&token));
    blocking(move || {
        let computers = app.accounts.family_computers(&id);
        let password = wanted.password.as_deref().filter(|p| !p.is_empty()).map(hash).transpose()?;
        let mut data = app.accounts.data();
        let account = data.account(&id).ok_or_else(|| fail(StatusCode::NOT_FOUND, "No such account."))?;
        if account.role == Role::Admin && (wanted.add.is_some() || wanted.unlimited.is_some()) {
            return Err(bad("The admin has no credits: it only manages accounts."));
        }
        match wanted.unlimited {
            Some(true) => account.credits = None,
            Some(false) => account.credits = Some(account.credits.unwrap_or(0)),
            None => {}
        }
        if let (Some(add), Some(credits)) = (wanted.add, account.credits) {
            account.credits = Some(i64::from(credits).saturating_add(add).clamp(0, i64::from(MOST_CREDITS)) as u32);
        }
        if account.bot.is_some() && password.is_some() {
            return Err(bad("A bot has no password. Its manager makes it a new key."));
        }
        let reset = password.is_some();
        if let Some(password) = password {
            account.password = password;
        }
        // The admin changing their own password stays signed in, here only.
        if reset && id == who.id {
            data.sessions.retain(|token, s| s.account != id || Some(token) == current.as_ref());
        } else if reset {
            data.drop_invites(&id);
            data.sessions.retain(|_, s| s.account != id);
            data.computers.retain(|c| c.account != id);
            // Whoever had the password may have had the bots' keys.
            data.revoke_bots(&id);
        }
        app.accounts.keep(&data)?;
        drop(data);
        app.release_gone(computers);
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

async fn remove(State(app): State<Arc<App>>, Extension(who): Extension<Who>, UrlPath(id): UrlPath<String>) -> Result<StatusCode, Failure> {
    only_admin(&who)?;
    if id == OWNER || id == ADMIN {
        return Err(bad("The admin and the computer's owner can't be removed."));
    }
    let (gone, computers) = {
        let mut data = app.accounts.data();
        if data.account(&id).is_none() {
            return Err(fail(StatusCode::NOT_FOUND, "No such account."));
        }
        // Their bots go with them.
        let gone = data.family(&id);
        let computers = data.forget(&gone);
        app.accounts.keep(&data)?;
        (gone, computers)
    };
    blocking(move || {
        crate::erase::accounts(&app, &gone, &computers);
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

#[derive(Deserialize)]
struct Processing {
    server: bool,
}

/// The owner's switch for AI work on this computer.
async fn set_processing(State(app): State<Arc<App>>, Extension(who): Extension<Who>, Json(wanted): Json<Processing>) -> Result<StatusCode, Failure> {
    who.only_owner()?;
    let mut data = app.accounts.data();
    data.server_ai_off = !wanted.server;
    app.accounts.keep(&data)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn set_prices(State(app): State<Arc<App>>, Extension(who): Extension<Who>, Json(wanted): Json<Prices>) -> Result<StatusCode, Failure> {
    only_admin(&who)?;
    let mut data = app.accounts.data();
    let most = |p: u32| p.min(MOST_CREDITS);
    data.prices = Prices { sync: most(wanted.sync), karaoke: most(wanted.karaoke), video: most(wanted.video), welcome: most(wanted.welcome), reward: most(wanted.reward), storage: most(wanted.storage) };
    app.accounts.keep(&data)?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) fn routes() -> Router<Arc<App>> {
    Router::new()
        .merge(computers::routes())
        .merge(bots::routes())
        .merge(sharing::routes())
        .route("/api/account/session", get(session))
        .route("/api/account/setup", post(setup).layer(DefaultBodyLimit::max(MOST_FORM)))
        .route("/api/account/login", post(login).layer(DefaultBodyLimit::max(MOST_FORM)))
        .route("/api/account/logout", post(logout))
        .route("/api/account/profile", put(edit_profile))
        .route("/api/account/password", put(change_password))
        .route("/api/account/picture", put(set_picture).delete(drop_picture).layer(DefaultBodyLimit::max(MOST_PICTURE)))
        .route("/api/account/picture/{id}", get(picture))
        .route("/api/admin/accounts", get(all).post(create))
        .route("/api/admin/accounts/{id}", put(manage).delete(remove))
        .route("/api/admin/prices", put(set_prices))
        .route("/api/account/processing", put(set_processing))
        .merge(invites::routes())
        .merge(public::routes())
}

/// What can be asked for without being signed in: the sign-in page and what it is made of.
pub(crate) fn open_to_all(path: &str) -> bool {
    invites::OPEN.contains(&path) || public::open(path) || crate::public::open(path) || crate::links::open(path) || crate::legal::open(path) || matches!(
        path,
        "/account.js" | "/account.css" | "/font.woff2"
            | "/api/account/session" | "/api/account/setup" | "/api/account/login" | "/api/account/logout"
    )
}
