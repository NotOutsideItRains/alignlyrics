//! How much computer time each account has lent to others and used of theirs, like the upload and
//! download of a torrent. Work done for oneself, or between a manager and their bots, counts for
//! neither side. Only its account sees the figures until it chooses to show them on its profile.
use super::{fail, Accounts, Data, Who, OWNER};
use crate::server::{App, Failure};
use axum::{extract::State, http::StatusCode, routing::put, Extension, Json, Router};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Sharing {
    /// Seconds this account's computers have worked for others.
    pub lent: f64,
    /// Seconds others' computers have worked for this account.
    pub used: f64,
    /// Jobs behind each of those.
    pub lent_jobs: u32,
    pub used_jobs: u32,
    /// Whether everyone signed in sees it on the profile.
    pub public: bool,
}

impl Data {
    fn sharing_of(&self, id: &str) -> Sharing {
        self.sharing.get(id).copied().unwrap_or_default()
    }
}

impl Accounts {
    /// Notes a finished job that `lender`'s computer did for `borrower`.
    pub(crate) fn shared_work(&self, lender: &str, borrower: &str, took: Duration) {
        let mut data = self.data();
        let there = |id: &str| data.accounts.iter().any(|a| a.id == id);
        if !there(lender) || !there(borrower) || data.payer(lender) == data.payer(borrower) {
            return;
        }
        let seconds = took.as_secs_f64();
        let by = data.sharing.entry(lender.to_string()).or_default();
        (by.lent, by.lent_jobs) = (by.lent + seconds, by.lent_jobs.saturating_add(1));
        let of = data.sharing.entry(borrower.to_string()).or_default();
        (of.used, of.used_jobs) = (of.used + seconds, of.used_jobs.saturating_add(1));
        self.save_or_say(&data);
    }

    /// Seconds lent computers have worked for other people, everyone together.
    pub(crate) fn lent_in_all(&self) -> f64 {
        // An empty sum of floats is -0.
        self.data().sharing.values().map(|s| s.lent).sum::<f64>() + 0.0
    }

    /// The best ratios among those who chose to show theirs: name, seconds lent and used.
    pub(crate) fn leaders(&self, most: usize) -> Vec<(String, f64, f64)> {
        let data = self.data();
        let mut shown: Vec<(String, f64, f64)> = data
            .accounts
            .iter()
            .filter(|a| a.role == super::Role::User && data.sharing_of(data.payer(&a.id)).public)
            .filter_map(|a| {
                let s = data.sharing_of(&a.id);
                let name = if a.bot.is_some() { format!("{} [BOT]", a.name) } else { a.name.clone() };
                (s.lent > 0.0).then_some((name, s.lent, s.used))
            })
            .collect();
        // With nothing used a ratio has no end, so those come first, the most lent ahead.
        let ratio = |lent: f64, used: f64| if used > 0.0 { lent / used } else { f64::INFINITY };
        shown.sort_by(|a, b| ratio(b.1, b.2).total_cmp(&ratio(a.1, a.2)).then(b.1.total_cmp(&a.1)));
        shown.truncate(most);
        shown
    }

    /// An account's own figures. The admin only manages accounts, so has none.
    pub(super) fn own_sharing(&self, data: &Data, id: &str) -> Option<Sharing> {
        data.accounts.iter().any(|a| a.id == id && a.role == super::Role::User).then(|| data.sharing_of(id))
    }

    /// What `viewer` may see of an account's figures on its profile. A bot's follow its manager's
    /// choice, and its manager always sees them.
    pub(crate) fn sharing_seen(&self, id: &str, viewer: &str) -> Option<Sharing> {
        let data = self.data();
        let public = data.sharing_of(data.payer(id)).public;
        let allowed = public || data.payer(id) == viewer;
        allowed.then(|| Sharing { public, ..data.sharing_of(id) })
    }

    fn show_sharing(&self, id: &str, public: bool) -> Result<(), Failure> {
        let mut data = self.data();
        data.sharing.entry(id.to_string()).or_default().public = public;
        self.keep(&data)
    }
}

#[derive(Deserialize)]
struct Shown {
    public: bool,
}

async fn set(State(app): State<Arc<App>>, Extension(who): Extension<Who>, Json(wanted): Json<Shown>) -> Result<StatusCode, Failure> {
    if who.id != OWNER && app.accounts.public(&who.id).is_none() {
        return Err(fail(StatusCode::FORBIDDEN, "This account has no profile."));
    }
    app.accounts.show_sharing(&who.id, wanted.public)?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn routes() -> Router<Arc<App>> {
    Router::new().route("/api/account/sharing", put(set))
}

#[cfg(test)]
mod tests {
    use super::super::New;
    use super::*;

    #[test]
    fn only_work_for_others_counts_and_it_stays_private_until_shown() {
        let folder = std::env::temp_dir().join(format!("alignlyrics-sharing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let accounts = Accounts::open(&folder).unwrap();
        let new = |name: &str| New { username: name.into(), name: String::new(), password: "a long password".into() };
        accounts.first(&new("admin"), &new("me")).unwrap();
        let mut other = accounts.data().accounts[1].clone();
        (other.id, other.username) = ("friend".into(), "friend".into());
        accounts.data().accounts.push(other);

        accounts.shared_work(OWNER, OWNER, Duration::from_secs(50));
        accounts.shared_work("friend", OWNER, Duration::from_secs(30));
        accounts.shared_work(OWNER, "friend", Duration::from_secs(90));

        let mine = accounts.sharing_seen(OWNER, OWNER).unwrap();
        assert_eq!((mine.lent, mine.used, mine.lent_jobs, mine.used_jobs), (90.0, 30.0, 1, 1));
        assert!(accounts.sharing_seen(OWNER, "friend").is_none());
        accounts.show_sharing(OWNER, true).unwrap();
        assert_eq!(accounts.sharing_seen(OWNER, "friend").map(|s| s.lent), Some(90.0));
        // Kept over a restart.
        let again = Accounts::open(&folder).unwrap();
        assert_eq!(again.sharing_seen(OWNER, "friend").map(|s| s.used), Some(30.0));
        let _ = std::fs::remove_dir_all(folder);
    }
}
