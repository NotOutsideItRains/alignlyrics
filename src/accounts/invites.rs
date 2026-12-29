//! Links that let someone in, and links that give credits.
//!
//! Each account may have `MONTHLY` invites in a calendar month (UTC): one counts once it is used,
//! or while it can still be. Only the admin makes credit links, and each account can use one once.
use super::public::{self, Peer};
use super::*;
use axum::extract::DefaultBodyLimit;

const MONTHLY: usize = 3;
/// How long an unused invite works.
const LASTS: u64 = 7 * 24 * 60 * 60;
const MOST_LINKS: usize = 100;

#[derive(Serialize, Deserialize)]
pub(super) struct Invite {
    code: String,
    /// The account that made it.
    pub(super) by: String,
    made: u64,
    used_by: Option<String>,
}

impl Invite {
    fn open(&self, now: u64) -> bool {
        self.used_by.is_none() && now < self.made + LASTS
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Link {
    code: String,
    credits: u32,
    /// How many accounts may use it.
    uses: u32,
    used_by: Vec<String>,
}

/// The year and month a time falls in (Howard Hinnant's civil-from-days).
fn month(seconds: u64) -> (u64, u64) {
    let days = seconds / 86_400 + 719_468;
    let (era, of_era) = (days / 146_097, days % 146_097);
    let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let from_march = (5 * of_year + 2) / 153;
    let month = if from_march < 10 { from_march + 3 } else { from_march - 9 };
    (era * 400 + year + u64::from(month <= 2), month)
}

impl Data {
    fn left(&self, by: &str, now: u64) -> usize {
        let taken = |i: &&Invite| i.by == by && month(i.made) == month(now) && (i.used_by.is_some() || i.open(now));
        MONTHLY.saturating_sub(self.invites.iter().filter(taken).count())
    }

    /// Invites they made that nobody has used, which whoever had their password may hold.
    pub(super) fn drop_invites(&mut self, by: &str) {
        self.invites.retain(|i| i.by != by || i.used_by.is_some());
    }

    /// Their invites go. Where they used one, or a credit link, it still counts as used.
    pub(super) fn forget_invites(&mut self, gone: &[String]) {
        self.invites.retain(|i| !gone.contains(&i.by));
        let used = self.invites.iter_mut().filter_map(|i| i.used_by.as_mut()).chain(self.links.iter_mut().flat_map(|l| l.used_by.iter_mut()));
        for id in used.filter(|id| gone.contains(id)) {
            *id = crate::erase::REMOVED.into();
        }
    }

    pub(super) fn invite(&self, code: &str, now: u64) -> Result<usize, Failure> {
        // An invite from an account that has since been removed is no good.
        let good = |i: &Invite| i.code == code && i.open(now) && self.accounts.iter().any(|a| a.id == i.by);
        self.invites.iter().position(good).ok_or_else(|| fail(StatusCode::NOT_FOUND, "That invite has been used or has run out."))
    }
}

/// Only people have invites: the admin makes accounts directly.
fn only_user(who: &Who) -> Result<(), Failure> {
    (who.role == Role::User).then_some(()).ok_or_else(|| fail(StatusCode::FORBIDDEN, "The admin account only manages accounts."))
}

#[derive(Serialize)]
struct Listed {
    code: String,
    until: u64,
    /// The name of whoever used it.
    used_by: Option<String>,
}

#[derive(Serialize)]
struct Mine {
    left: usize,
    most: usize,
    /// This month's, and any older one that still works.
    invites: Vec<Listed>,
    /// Where other devices open this page, when they can.
    page: Option<String>,
}

async fn mine(State(app): State<Arc<App>>, Extension(who): Extension<Who>, headers: HeaderMap) -> Result<Json<Mine>, Failure> {
    only_user(&who)?;
    let page = app.page_address(&headers);
    let data = app.accounts.data();
    let now = now();
    let name = |id: &str| data.accounts.iter().find(|a| a.id == id).map_or_else(|| "someone since removed".into(), |a| a.name.clone());
    let invites = data
        .invites
        .iter()
        .filter(|i| i.by == who.id && (i.open(now) || i.used_by.is_some() && month(i.made) == month(now)))
        .map(|i| Listed { code: i.code.clone(), until: i.made + LASTS, used_by: i.used_by.as_deref().map(name) })
        .collect();
    Ok(Json(Mine { left: data.left(&who.id, now), most: MONTHLY, invites, page }))
}

async fn make_invite(State(app): State<Arc<App>>, Extension(who): Extension<Who>) -> Result<StatusCode, Failure> {
    only_user(&who)?;
    let code = random(16)?;
    let mut data = app.accounts.data();
    let now = now();
    if data.left(&who.id, now) == 0 {
        return Err(fail(StatusCode::FORBIDDEN, format!("You have used this month's {MONTHLY} invites.")));
    }
    // Nothing older than this month matters once it can't be used.
    data.invites.retain(|i| i.open(now) || month(i.made) == month(now));
    data.invites.push(Invite { code, by: who.id.clone(), made: now, used_by: None });
    app.accounts.keep(&data)?;
    Ok(StatusCode::CREATED)
}

/// Takes back an invite nobody has used.
async fn drop_invite(State(app): State<Arc<App>>, Extension(who): Extension<Who>, UrlPath(code): UrlPath<String>) -> Result<StatusCode, Failure> {
    let mut data = app.accounts.data();
    data.invites.retain(|i| !(i.code == code && i.by == who.id && i.used_by.is_none()));
    app.accounts.keep(&data)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Code {
    code: String,
}

#[derive(Serialize)]
struct From {
    by: String,
}

/// Who an invite is from, for someone who has no account yet.
async fn look(State(app): State<Arc<App>>, peer: Peer, Json(wanted): Json<Code>) -> Result<Json<From>, Failure> {
    let counts = [public::by_address(&peer)];
    app.accounts.attempt(&counts)?;
    let data = app.accounts.data();
    let at = data.invite(&wanted.code, now())?;
    app.accounts.forgive(&counts);
    let by = data.accounts.iter().find(|a| a.id == data.invites[at].by).map_or_else(String::new, |a| a.name.clone());
    Ok(Json(From { by }))
}

#[derive(Deserialize)]
struct Joining {
    code: String,
    #[serde(flatten)]
    new: New,
}

async fn join(State(app): State<Arc<App>>, peer: Peer, Json(wanted): Json<Joining>) -> Result<Response, Failure> {
    blocking(move || {
        // Checked first, so that only someone with a good invite makes the server hash a password.
        let counts = [public::by_address(&peer)];
        app.accounts.attempt(&counts)?;
        app.accounts.data().invite(&wanted.code, now())?;
        // The try is taken back only once an account is made, so one unused invite can't be used
        // to make the server hash passwords, or to ask which usernames are taken, without end.
        let username = username(&wanted.new.username)?;
        let password = hash(&wanted.new.password)?;
        let id = random(8)?;
        let mut data = app.accounts.data();
        let at = data.invite(&wanted.code, now())?;
        if data.accounts.iter().filter(|a| a.bot.is_none()).count() >= MOST_ACCOUNTS {
            return Err(bad("There are too many accounts."));
        }
        if data.accounts.iter().any(|a| a.username == username) {
            return Err(fail(StatusCode::CONFLICT, "That username is taken."));
        }
        let name = shown_name(&wanted.new.name, &username);
        let credits = Some(data.prices.welcome);
        let by = data.invites[at].by.clone();
        data.accounts.push(Account { id: id.clone(), username, name, about: String::new(), role: Role::User, password, credits, picture: None, invited_by: Some(by), bot: None });
        data.invites[at].used_by = Some(id.clone());
        app.accounts.keep(&data)?;
        drop(data);
        app.accounts.forgive(&counts);
        signed_in(&app, &id)
    })
    .await
}

#[derive(Serialize)]
struct Redeemed {
    added: u32,
}

async fn redeem(
    State(app): State<Arc<App>>,
    Extension(who): Extension<Who>,
    peer: Peer,
    Json(wanted): Json<Code>,
) -> Result<Json<Redeemed>, Failure> {
    only_user(&who)?;
    let counts = [public::by_address(&peer)];
    app.accounts.attempt(&counts)?;
    let mut data = app.accounts.data();
    let Data { accounts, links, .. } = &mut *data;
    let link = links.iter_mut().find(|l| l.code == wanted.code);
    let link = link.ok_or_else(|| fail(StatusCode::NOT_FOUND, "That credit link no longer works."))?;
    app.accounts.forgive(&counts);
    if link.used_by.contains(&who.id) {
        return Err(fail(StatusCode::CONFLICT, "You have already used this link."));
    }
    if link.used_by.len() >= link.uses as usize {
        return Err(fail(StatusCode::GONE, "That credit link has been used up."));
    }
    let account = accounts.iter_mut().find(|a| a.id == who.id).ok_or_else(|| fail(StatusCode::UNAUTHORIZED, "Sign in again."))?;
    // Nothing to add to an unlimited account, so it doesn't use up a place.
    let Some(credits) = account.credits else { return Err(bad("Your credits are already unlimited.")) };
    account.credits = Some(credits.saturating_add(link.credits).min(MOST_CREDITS));
    link.used_by.push(who.id.clone());
    let added = link.credits;
    app.accounts.keep(&data)?;
    Ok(Json(Redeemed { added }))
}

#[derive(Serialize)]
struct Links {
    links: Vec<Link>,
    page: Option<String>,
}

async fn links(State(app): State<Arc<App>>, Extension(who): Extension<Who>, headers: HeaderMap) -> Result<Json<Links>, Failure> {
    only_admin(&who)?;
    let page = app.page_address(&headers);
    Ok(Json(Links { links: app.accounts.data().links.clone(), page }))
}

#[derive(Deserialize)]
struct Wanted {
    credits: u32,
    uses: u32,
}

async fn make_link(State(app): State<Arc<App>>, Extension(who): Extension<Who>, Json(wanted): Json<Wanted>) -> Result<StatusCode, Failure> {
    only_admin(&who)?;
    if wanted.credits == 0 || wanted.uses == 0 {
        return Err(bad("A link needs at least 1 credit and 1 use."));
    }
    let code = random(16)?;
    let mut data = app.accounts.data();
    if data.links.len() >= MOST_LINKS {
        return Err(bad("There are too many links. Remove some first."));
    }
    let (credits, uses) = (wanted.credits.min(MOST_CREDITS), wanted.uses.min(MOST_ACCOUNTS as u32));
    data.links.push(Link { code, credits, uses, used_by: Vec::new() });
    app.accounts.keep(&data)?;
    Ok(StatusCode::CREATED)
}

async fn drop_link(State(app): State<Arc<App>>, Extension(who): Extension<Who>, UrlPath(code): UrlPath<String>) -> Result<StatusCode, Failure> {
    only_admin(&who)?;
    let mut data = app.accounts.data();
    data.links.retain(|l| l.code != code);
    app.accounts.keep(&data)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Asked for by someone who isn't signed in.
pub(super) const OPEN: [&str; 2] = ["/api/account/invite", "/api/account/join"];

pub(super) fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/api/account/invites", get(mine).post(make_invite))
        .route("/api/account/invites/{code}", delete(drop_invite))
        .route("/api/account/invite", post(look).layer(DefaultBodyLimit::max(MOST_FORM)))
        .route("/api/account/join", post(join).layer(DefaultBodyLimit::max(MOST_FORM)))
        .route("/api/account/redeem", post(redeem))
        .route("/api/admin/links", get(links).post(make_link))
        .route("/api/admin/links/{code}", delete(drop_link))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_a_month_of_invites() {
        assert_eq!(month(0), (1970, 1));
        // The last second of February 2028, a leap year, and the first of March.
        assert_eq!(month(1_835_481_599), (2028, 2));
        assert_eq!(month(1_835_481_600), (2028, 3));
        let now = 1_835_481_600 + 20 * 86_400;
        let invite = |made, used_by: Option<&str>| Invite { code: "c".into(), by: "a".into(), made, used_by: used_by.map(String::from) };
        // Used this month, waiting, run out unused, and used last month.
        let data = Data { invites: vec![invite(now - 9 * 86_400, Some("b")), invite(now, None), invite(now - 8 * 86_400, None), invite(now - 25 * 86_400, Some("c"))], ..Data::default() };
        assert_eq!(data.left("a", now), 1);
        assert_eq!(data.left("b", now), 3);
    }
}
