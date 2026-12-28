//! What goes with an account when it is removed, beyond the account itself: its videos and their
//! public links, everything social, its place in the queue, and its name on anything that stays.
//! Songs, lyrics and corrections it added stay, for the others who use them.
use crate::server::{App, Failure};
use crate::{details, exports, social, work};

/// Stands where a removed account's id was. No account can have it.
pub(crate) const REMOVED: &str = "removed";

/// Clears up after `gone`, a person and their bots, whose computers were `computers` (account and
/// id). The accounts are removed already, and their lock must not be held: work that is dropped
/// here gives its credits back.
pub(crate) fn accounts(app: &App, gone: &[String], computers: &[(String, String)]) {
    for (account, computer) in computers {
        app.work.release(account, computer);
    }
    for id in gone {
        app.work.forget(id);
    }
    let videos = exports::erase(&app.folder, gone);
    // Each on its own, so that one damaged file doesn't keep the rest.
    let said = |what: &str, result: Result<(), Failure>| {
        if let Err((_, why)) = result {
            crate::say!("Could not clear a removed account from {what}: {why}");
        }
    };
    said("the social records", social::erase(app, gone, &videos));
    said("the song details", details::erase(app, gone));
    work::erase(&app.folder, gone);
    for id in gone {
        let _ = std::fs::remove_dir_all(app.accounts.home(id));
        app.accounts.drop_picture_of(id);
    }
}
