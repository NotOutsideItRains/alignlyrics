//! Bot accounts: automated accounts that a member makes and answers for, run only through the API.
//!
//! A bot has no password and never signs in. It sends its key as `Authorization: Bearer alb_…`, and
//! the key opens only what the bot was made for. It spends its own credits, which only the admin
//! gives. What counts per person, such as storage and rewards for lending, counts for its manager.
use super::*;
use axum::http::Method;

/// What a bot's key starts with.
pub(crate) const KEY: &str = "alb_";
/// How many bots one person may have.
const MOST: usize = 5;
const LONGEST_ABOUT: usize = 300;

/// What a bot is used for, which is all its key opens.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Use {
    Read,
    Add,
    Sync,
    Karaoke,
    Video,
    Compute,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Bot {
    /// The account that answers for it.
    pub(super) manager: String,
    uses: Vec<Use>,
    /// The hash of its key. Empty when it has none that works.
    token: String,
}

/// What anyone signed in may know about an account being a bot.
#[derive(Clone, Serialize)]
pub(crate) struct Seen {
    pub manager: String,
    pub manager_name: String,
    pub uses: Vec<Use>,
}

/// The bot a request's key belongs to.
pub(crate) struct Caller {
    pub who: Who,
    pub uses: Vec<Use>,
}

/// Whether a bot with these uses may ask for this. Anything not listed here is refused.
pub(crate) fn may(method: &Method, path: &str, uses: &[Use]) -> bool {
    use Use::*;
    let parts: Vec<&str> = path.split('/').skip(1).collect();
    let get = method == Method::GET || method == Method::HEAD;
    let (post, put, delete) = (method == Method::POST, method == Method::PUT, method == Method::DELETE);
    let has = |wanted: &[Use]| wanted.iter().any(|w| uses.contains(w));
    // The list of songs, which everything that works on a song starts from.
    let songs = [Read, Add, Sync, Karaoke, Video];
    match parts.as_slice() {
        ["api", "bot", "me"] => get,
        ["api", "songs"] => get && has(&songs),
        // How its own sync or karaoke is going, and taking it back.
        ["api", "job"] => (get || delete) && has(&[Sync, Karaoke]),
        ["api", "songs", _, "lyrics" | "ttml" | "generated" | "timing" | "enhanced"] => get && has(&[Read, Sync]),
        ["api", "songs", _, "art"] => get && has(&[Read]),
        ["api", "songs", _, "translations"] | ["api", "songs", _, "translations", _] => get && has(&[Read]),
        ["api", "details"] | ["api", "details", "all"] | ["api", "details", "cover", _] => get && has(&[Read]),
        ["api", "search"] => get && has(&[Add]),
        ["api", "import"] => post && has(&[Add]),
        ["api", "files", _] => put && has(&[Add]),
        ["api", "songs", _, "align"] => post && has(&[Sync]),
        ["api", "songs", _, "elsewhere"] => (get || post) && has(&[Sync]),
        ["api", "songs", _, "karaoke"] => post && has(&[Karaoke]),
        ["api", "songs", _, "instrumental" | "vocals"] => get && has(&[Karaoke]),
        ["api", "exports"] => (get || post) && has(&[Video]),
        ["api", "exports", _] => (get || delete) && has(&[Video]),
        ["api", "videos"] => get && has(&[Video]),
        ["api", "videos", _] => get && has(&[Video]),
        ["api", "videos", _, "shared"] => put && has(&[Video]),
        ["api", "computers"] => (get || post) && has(&[Compute]),
        ["api", "computers", _] => (put || delete) && has(&[Compute]),
        ["api", "helper", "models"] | ["api", "helper", "models", _] => get && has(&[Compute]),
        ["api", "helper", "programs" | "program"] => get && has(&[Compute]),
        _ => false,
    }
}

impl Data {
    /// The account that answers for this one: a bot's manager, or itself.
    pub(super) fn payer<'a>(&'a self, id: &'a str) -> &'a str {
        let bot = self.accounts.iter().find(|a| a.id == id).and_then(|a| a.bot.as_ref());
        bot.map_or(id, |b| &b.manager)
    }

    pub(super) fn seen_bot(&self, account: &Account) -> Option<Seen> {
        let bot = account.bot.as_ref()?;
        let manager = self.name_of(&Some(bot.manager.clone())).unwrap_or_default();
        Some(Seen { manager: bot.manager.clone(), manager_name: manager, uses: bot.uses.clone() })
    }

    /// Stops the keys of someone's bots, and of the computers those set up.
    pub(super) fn revoke_bots(&mut self, manager: &str) {
        let mut theirs = Vec::new();
        for account in &mut self.accounts {
            if let Some(bot) = account.bot.as_mut().filter(|b| b.manager == manager) {
                bot.token.clear();
                theirs.push(account.id.clone());
            }
        }
        self.computers.retain(|c| !theirs.contains(&c.account));
    }

    /// The account and its bots.
    pub(super) fn family(&self, id: &str) -> Vec<String> {
        let bots = self.accounts.iter().filter(|a| a.bot.as_ref().is_some_and(|b| b.manager == id));
        std::iter::once(id.to_string()).chain(bots.map(|a| a.id.clone())).collect()
    }

    /// The bot with this id, when `who` is its manager.
    fn mine(&mut self, id: &str, who: &Who) -> Result<&mut Account, Failure> {
        let found = self.accounts.iter_mut().find(|a| a.id == id && a.bot.as_ref().is_some_and(|b| b.manager == who.id));
        found.ok_or_else(|| fail(StatusCode::NOT_FOUND, "You have no such bot."))
    }
}

impl Accounts {
    pub(crate) fn payer(&self, id: &str) -> String {
        self.data().payer(id).to_string()
    }

    pub(crate) fn is_bot(&self, id: &str) -> bool {
        self.data().accounts.iter().any(|a| a.id == id && a.bot.is_some())
    }

    /// The bot a key belongs to.
    pub(crate) fn bot_of(&self, key: &str) -> Option<Caller> {
        if !key.starts_with(KEY) {
            return None;
        }
        let key = hashed(key);
        self.data().accounts.iter().find_map(|a| {
            let bot = a.bot.as_ref().filter(|b| b.token == key)?;
            Some(Caller { who: Who { id: a.id.clone(), role: Role::User }, uses: bot.uses.clone() })
        })
    }
}

/// Bots are made by people, not by the admin, and not by other bots.
fn only_person(app: &App, who: &Who) -> Result<(), Failure> {
    (who.role == Role::User && !app.accounts.is_bot(&who.id))
        .then_some(())
        .ok_or_else(|| fail(StatusCode::FORBIDDEN, "Only members can have bots."))
}

fn chosen(uses: &[Use]) -> Result<Vec<Use>, Failure> {
    let mut uses = uses.to_vec();
    uses.sort_unstable();
    uses.dedup();
    if uses.is_empty() {
        return Err(bad("Pick at least one thing the bot is used for."));
    }
    Ok(uses)
}

fn new_key() -> Result<String, Failure> {
    Ok(format!("{KEY}{}", random(32)?))
}

#[derive(Serialize)]
struct Mine {
    #[serde(flatten)]
    profile: Profile,
    /// Whether it has a key that works.
    keyed: bool,
}

#[derive(Serialize)]
struct Listed {
    bots: Vec<Mine>,
    most: usize,
}

async fn list(State(app): State<Arc<App>>, Extension(who): Extension<Who>) -> Result<Json<Listed>, Failure> {
    only_person(&app, &who)?;
    let data = app.accounts.data();
    let bots = data
        .accounts
        .iter()
        .filter_map(|a| {
            let bot = a.bot.as_ref().filter(|b| b.manager == who.id)?;
            Some(Mine { profile: app.accounts.profile(&data, a), keyed: !bot.token.is_empty() })
        })
        .collect();
    Ok(Json(Listed { bots, most: MOST }))
}

#[derive(Deserialize)]
struct Wanted {
    #[serde(default)]
    username: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    about: String,
    uses: Vec<Use>,
}

/// A key is only ever told here, when it is made: what is kept of it is its hash.
#[derive(Serialize)]
struct Keyed {
    id: String,
    key: String,
}

async fn create(State(app): State<Arc<App>>, Extension(who): Extension<Who>, Json(wanted): Json<Wanted>) -> Result<Json<Keyed>, Failure> {
    only_person(&app, &who)?;
    let username = username(&wanted.username)?;
    let (id, key) = (random(8)?, new_key()?);
    let account = Account {
        id: id.clone(),
        name: shown_name(&wanted.name, &username),
        username,
        about: line(&wanted.about, LONGEST_ABOUT),
        role: Role::User,
        // No password matches this, and signing in refuses bots anyway.
        password: String::new(),
        credits: Some(0),
        picture: None,
        invited_by: None,
        bot: Some(Bot { manager: who.id.clone(), uses: chosen(&wanted.uses)?, token: hashed(&key) }),
    };
    let mut data = app.accounts.data();
    if data.family(&who.id).len() > MOST {
        return Err(fail(StatusCode::CONFLICT, format!("You can have {MOST} bots. Remove one first.")));
    }
    if data.accounts.iter().any(|a| a.username == account.username) {
        return Err(fail(StatusCode::CONFLICT, "That username is taken."));
    }
    let what = format!("A bot, {}, was made", account.name);
    data.accounts.push(account);
    app.accounts.keep(&data)?;
    crate::say!("{what} by {}", data.name_of(&Some(who.id)).unwrap_or_default());
    Ok(Json(Keyed { id, key }))
}

async fn edit(State(app): State<Arc<App>>, Extension(who): Extension<Who>, UrlPath(id): UrlPath<String>, Json(wanted): Json<Wanted>) -> Result<StatusCode, Failure> {
    only_person(&app, &who)?;
    let uses = chosen(&wanted.uses)?;
    let dropped = {
        let mut data = app.accounts.data();
        let account = data.mine(&id, &who)?;
        account.name = shown_name(&wanted.name, &account.username);
        account.about = line(&wanted.about, LONGEST_ABOUT);
        let lends = uses.contains(&Use::Compute);
        if let Some(bot) = account.bot.as_mut() {
            bot.uses = uses;
        }
        // A bot that no longer lends keeps no computers.
        let dropped: Vec<String> = data.computers.iter().filter(|c| !lends && c.account == id).map(|c| c.id.clone()).collect();
        data.computers.retain(|c| lends || c.account != id);
        app.accounts.keep(&data)?;
        dropped
    };
    dropped.iter().for_each(|pc| app.work.release(&id, pc));
    Ok(StatusCode::NO_CONTENT)
}

/// Makes a new key. The old one, and the computers set up with it, stop working.
async fn rekey(State(app): State<Arc<App>>, Extension(who): Extension<Who>, UrlPath(id): UrlPath<String>) -> Result<Json<Keyed>, Failure> {
    only_person(&app, &who)?;
    let key = new_key()?;
    let computers = app.accounts.computers(&id);
    {
        let mut data = app.accounts.data();
        if let Some(bot) = data.mine(&id, &who)?.bot.as_mut() {
            bot.token = hashed(&key);
        }
        data.computers.retain(|c| c.account != id);
        app.accounts.keep(&data)?;
    }
    computers.iter().for_each(|pc| app.work.release(&id, &pc.id));
    Ok(Json(Keyed { id, key }))
}

async fn remove(State(app): State<Arc<App>>, Extension(who): Extension<Who>, UrlPath(id): UrlPath<String>) -> Result<StatusCode, Failure> {
    only_person(&app, &who)?;
    let computers = app.accounts.computers(&id);
    {
        let mut data = app.accounts.data();
        data.mine(&id, &who)?;
        data.accounts.retain(|a| a.id != id);
        data.computers.retain(|c| c.account != id);
        data.pending.retain(|p| p.account != id);
        app.accounts.keep(&data)?;
    }
    computers.iter().for_each(|pc| app.work.release(&id, &pc.id));
    app.work.forget(&id);
    let _ = std::fs::remove_dir_all(app.accounts.home(&id));
    let _ = std::fs::remove_file(app.accounts.picture_file(&id));
    Ok(StatusCode::NO_CONTENT)
}

async fn set_picture(State(app): State<Arc<App>>, Extension(who): Extension<Who>, UrlPath(id): UrlPath<String>, body: Bytes) -> Result<StatusCode, Failure> {
    only_person(&app, &who)?;
    app.accounts.data().mine(&id, &who)?;
    keep_picture(&app, &id, &body)
}

#[derive(Serialize)]
struct Me {
    id: String,
    username: String,
    name: String,
    about: String,
    uses: Vec<Use>,
    /// None is unlimited.
    credits: Option<u32>,
    managed_by: String,
}

/// What a bot can ask about itself.
async fn me(State(app): State<Arc<App>>, Extension(who): Extension<Who>) -> Result<Json<Me>, Failure> {
    let data = app.accounts.data();
    let found = data.accounts.iter().find(|a| a.id == who.id).and_then(|a| Some((a, data.seen_bot(a)?)));
    let (a, bot) = found.ok_or_else(|| fail(StatusCode::FORBIDDEN, "That is for bots. Send a bot's key."))?;
    Ok(Json(Me {
        id: a.id.clone(),
        username: a.username.clone(),
        name: a.name.clone(),
        about: a.about.clone(),
        uses: bot.uses,
        credits: a.credits,
        managed_by: bot.manager_name,
    }))
}

pub(super) fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/api/account/bots", get(list).post(create))
        .route("/api/account/bots/{id}", put(edit).delete(remove))
        .route("/api/account/bots/{id}/key", post(rekey))
        .route("/api/account/bots/{id}/picture", put(set_picture).layer(DefaultBodyLimit::max(MOST_PICTURE)))
        .route("/api/bot/me", get(me))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_opens_only_what_the_bot_is_for() {
        let yes = |method: Method, path: &str, uses: &[Use]| may(&method, path, uses);
        assert!(yes(Method::GET, "/api/bot/me", &[Use::Compute]));
        assert!(yes(Method::POST, "/api/songs/A%20-%20B.opus/align", &[Use::Sync]));
        assert!(yes(Method::GET, "/api/songs", &[Use::Add]));
        assert!(!yes(Method::GET, "/api/songs", &[Use::Compute]));
        assert!(!yes(Method::POST, "/api/songs/a/align", &[Use::Read, Use::Video]));
        assert!(!yes(Method::DELETE, "/api/songs/a", &[Use::Add]));
        let all = [Use::Read, Use::Add, Use::Sync, Use::Karaoke, Use::Video, Use::Compute];
        // Never its own or anyone's account, chatting, following, or the admin's work.
        for path in ["/", "/api/account/session", "/api/account/bots", "/api/account/redeem", "/api/account/password",
            "/api/admin/accounts", "/api/videos/a/comments", "/api/videos/a/like", "/api/people/a/follow", "/api/social/send",
            "/api/settings", "/api/key", "/api/work/next"]
        {
            for method in [Method::GET, Method::POST, Method::PUT, Method::DELETE] {
                assert!(!may(&method, path, &all), "{method} {path}");
            }
        }
    }
}
