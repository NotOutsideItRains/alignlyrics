//! AI work (timing lyrics, separating vocals) that waits its turn, and the PCs people lend for it.
//!
//! A task is done by this computer, when that is switched on and it is free, or by a lent PC that
//! asks for one. Waiting tasks are only held in memory, and nothing is charged until one is done.
//! What a lent PC sends back is checked before it is kept.
use crate::accounts::{computers::Computer, Who, Work, OWNER};
use crate::library::{APPLE, AUTHOR, CANVAS, ENHANCED, INSTRUMENTAL, OWN, PICTURE, STEREO, TAGS, TRANSLATIONS, VIDEO, VIDEO_INFO, VOCALS};
use crate::pipeline::{beside, lyrics_of};
use crate::server::{blocking, fail, App, Failure};
use crate::{audio, lrc};
use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Path as UrlPath, Query, Request, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Extension, Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tower::ServiceExt;
use tower_http::services::ServeFile;

/// A lent PC that asked this recently is there to take work.
const AROUND: Duration = Duration::from_secs(12);
/// One that holds a task and has said nothing this long has gone.
const SILENT: Duration = Duration::from_secs(30);
/// How long an ended task still answers, so the page sees how it ended.
const ENDED: Duration = Duration::from_secs(60);
/// Lent PCs that may fail at a task before it is given up.
const TRIES: usize = 3;
const MOST_WAITING: usize = 50;
const MOST_RESULT: usize = 300 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Kind {
    Sync,
    Karaoke,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Sync => "Sync",
            Kind::Karaoke => "Karaoke",
        }
    }

    pub fn work(self) -> Work {
        match self {
            Kind::Sync => Work::Sync,
            Kind::Karaoke => Work::Karaoke,
        }
    }
}

#[derive(Clone)]
pub(crate) struct Task {
    id: String,
    pub file: String,
    pub song: PathBuf,
    pub kind: Kind,
    pub who: Who,
    /// The lent PC that has it.
    holder: Option<Holder>,
    stage: &'static str,
    done: usize,
    total: usize,
    /// The computers that failed at it. Its owner's other computers may still try.
    refused: Vec<String>,
    error: Option<String>,
    /// When a lent PC took it, and when its present step began.
    since: (Instant, Instant),
    ended: Option<Instant>,
}

#[derive(Clone)]
struct Holder {
    account: String,
    /// Which of the account's PCs.
    pc: String,
    heard: Instant,
}

impl Task {
    /// Seconds a piece took, when it has just separated a song.
    fn pace(&self) -> Option<f64> {
        (self.stage == "separating" && self.total >= 2 && self.done > 0).then(|| self.since.1.elapsed().as_secs_f64() / self.total as f64)
    }

    fn held_by(&self, account: &str) -> bool {
        self.holder.as_ref().is_some_and(|h| h.account == account)
    }

    fn back_to_waiting(&mut self) {
        (self.holder, self.stage, self.done, self.total) = (None, "waiting", 0, 0);
    }
}

/// The most jobs one lent PC is given at once.
const MOST_SLOTS: usize = 8;

/// How long a job is kept for a faster PC that has room before a slower one may have it.
const KEPT_FOR_FASTER: Duration = Duration::from_secs(10);
/// A PC asks every few seconds, so one heard from this lately is about to ask again.
const ASKING: Duration = Duration::from_secs(7);

/// Whether a PC at pace `a` is clearly quicker than one at `b`. Pace is seconds for a piece of a
/// song, so less is quicker. One not timed yet goes first, which is how it gets timed.
fn quicker(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (None, Some(_)) => true,
        (Some(a), Some(b)) => a < b * 0.8,
        _ => false,
    }
}

/// What a lent PC says it is, when its owner chose to show that.
#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct Specs {
    #[serde(default)]
    pub cpu: String,
    #[serde(default)]
    pub gpu: String,
    #[serde(default)]
    pub memory: String,
    #[serde(default)]
    pub os: String,
}

struct Lent {
    account: String,
    /// Its owner's display name, for the log.
    name: String,
    pc: String,
    /// How many jobs it takes at once.
    slots: usize,
    /// Whether it has what a lyrics video takes.
    video: bool,
    heard: Instant,
    specs: Option<Specs>,
    pace: Option<f64>,
}

#[derive(Default)]
struct Inner {
    tasks: Vec<Task>,
    lent: Vec<Lent>,
    /// When each set-up computer last asked, lending or not.
    seen: std::collections::HashMap<String, Instant>,
    /// When a helper too old to be given work last asked, by account.
    outdated: std::collections::HashMap<String, Instant>,
}

impl Inner {
    /// Gives back the tasks of PCs that have gone, and forgets what is over.
    fn tidy(&mut self) {
        self.lent.retain(|l| {
            let there = l.heard.elapsed() < AROUND;
            if !there {
                crate::say!("{}'s PC left (not heard from)", l.name);
            }
            there
        });
        for task in &mut self.tasks {
            if task.holder.as_ref().is_some_and(|h| h.heard.elapsed() >= SILENT) {
                crate::say!("{} of \"{}\": the PC doing it went quiet, waiting again", task.kind.name(), task.file);
                task.back_to_waiting();
            }
        }
        // A sync separates the song too, so a karaoke track waiting for the same one is then ready.
        for task in &mut self.tasks {
            if task.kind == Kind::Karaoke && task.ended.is_none() && task.holder.is_none() && crate::pipeline::in_stereo(&task.song) {
                crate::say!("Karaoke of \"{}\": ready, from the separation already done", task.file);
                (task.stage, task.ended) = ("done", Some(Instant::now()));
            }
        }
        self.tasks.retain(|t| t.ended.is_none_or(|at| at.elapsed() < ENDED));
    }

    /// The job on a lent PC that is separating this one's song, which this one waits for so that
    /// the song is separated once.
    fn separating(&self, task: &Task) -> Option<&Task> {
        let other = self.tasks.iter().find(|t| t.id != task.id && t.ended.is_none() && t.holder.is_some() && t.file == task.file)?;
        (!crate::pipeline::in_stereo(&task.song)).then_some(other)
    }

    /// The oldest waiting job for a PC. Faster PCs with room get first go at as many jobs as they
    /// have room for, unless a job has already waited a while. `here` is the song this computer is separating.
    fn pick(&self, pc: &str, pace: Option<f64>, here: Option<&str>) -> Option<usize> {
        let mut spoken_for = 0;
        for (at, task) in self.tasks.iter().enumerate() {
            let taken = task.ended.is_some() || task.holder.is_some() || task.refused.iter().any(|r| r == pc);
            if taken || here == Some(task.file.as_str()) || self.separating(task).is_some() {
                continue;
            }
            let room: usize = self
                .lent
                .iter()
                .filter(|l| l.heard.elapsed() < ASKING && quicker(l.pace, pace) && !task.refused.contains(&l.pc))
                .map(|l| l.slots.saturating_sub(self.holding(&l.account, &l.pc)))
                .sum();
            if spoken_for >= room || task.since.0.elapsed() >= KEPT_FOR_FASTER {
                return Some(at);
            }
            spoken_for += 1;
        }
        None
    }

    /// Whether a lent PC is there with nothing to do, that hasn't already failed at this.
    fn free(&self, refused: &[String]) -> bool {
        self.lent.iter().any(|l| self.holding(&l.account, &l.pc) < l.slots && !refused.contains(&l.pc))
    }

    fn holding(&self, account: &str, pc: &str) -> usize {
        let ai = self.tasks.iter().filter(|t| t.ended.is_none() && t.holder.as_ref().is_some_and(|h| h.account == account && h.pc == pc)).count();
        ai + crate::exports::holding(account, pc)
    }

    fn held(&mut self, id: &str, by: &str) -> Result<&mut Task, Failure> {
        let task = self.tasks.iter_mut().find(|t| t.id == id && t.ended.is_none() && t.held_by(by));
        task.ok_or_else(|| fail(StatusCode::GONE, "That job isn't yours any more."))
    }
}

#[derive(Default)]
pub(crate) struct Queue(Mutex<Inner>);

impl Queue {
    /// The lent PCs that have room for a video now.
    pub(crate) fn video_pcs(&self) -> Vec<String> {
        let inner = self.lock();
        inner.lent.iter().filter(|l| l.video && inner.holding(&l.account, &l.pc) < l.slots).map(|l| l.pc.clone()).collect()
    }

    /// Whether a computer's helper is running, and how many jobs it is on.
    pub(crate) fn computer(&self, account: &str, id: &str) -> (bool, usize) {
        let inner = self.lock();
        (inner.seen.get(id).is_some_and(|at| at.elapsed() < AROUND), inner.holding(account, id))
    }

    /// Whether a computer's helper said it can draw videos, while it is lent.
    pub(crate) fn films(&self, id: &str) -> Option<bool> {
        self.lock().lent.iter().find(|l| l.pc == id).map(|l| l.video)
    }

    /// Why each of the asker's own computers isn't taking a waiting job, for those where there is a
    /// reason. Nothing is said about anyone else's.
    pub(crate) fn why(&self, app: &App, account: &str, refused: &[String], video: bool) -> Option<String> {
        let computers = app.accounts.computers(account);
        let inner = self.lock();
        let reason = |c: &crate::accounts::computers::Computer| {
            let lent = inner.lent.iter().find(|l| l.pc == c.id);
            Some(if !inner.seen.get(&c.id).is_some_and(|at| at.elapsed() < AROUND) {
                "its helper isn't running"
            } else if !c.on {
                "lending is switched off"
            } else if refused.contains(&c.id) {
                "it already failed at this one"
            } else if video && lent.is_some_and(|l| !l.video) {
                "it can't draw videos (that takes Chrome, Chromium or Edge, and ffmpeg with libx264)"
            } else if lent.is_some_and(|l| inner.holding(account, &c.id) >= l.slots) {
                "it has no room for another job"
            } else {
                return None;
            })
        };
        let mut said: Vec<String> = computers.iter().filter_map(|c| Some(format!("{}: {}.", c.name, reason(c)?))).collect();
        if inner.outdated.get(account).is_some_and(|at| at.elapsed() < AROUND) {
            said.push("A helper that is out of date is running. Download it again.".into());
        }
        (!said.is_empty()).then(|| said.join(" "))
    }

    /// Whether a helper of this account is asking for work it can't be given, being too old.
    pub(crate) fn outdated(&self, account: &str) -> bool {
        self.lock().outdated.get(account).is_some_and(|at| at.elapsed() < AROUND)
    }

    /// Drops what an account that is gone had asked for.
    pub(crate) fn forget(&self, account: &str) {
        self.lock().tasks.retain(|t| t.who.id != account);
    }

    /// Takes back everything a computer holds, and stops counting on it.
    pub(crate) fn release(&self, account: &str, id: &str) {
        let mut inner = self.lock();
        inner.lent.retain(|l| !(l.account == account && l.pc == id));
        let theirs = |t: &&mut Task| t.holder.as_ref().is_some_and(|h| h.account == account && h.pc == id);
        inner.tasks.iter_mut().filter(theirs).for_each(Task::back_to_waiting);
        crate::exports::drop_held(account, Some(id), &[]);
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        let mut inner = self.0.lock().unwrap_or_else(|e| e.into_inner());
        inner.tidy();
        inner
    }
}

/* ---------- Who synced a song ---------- */

const SYNCED: &str = ".synced.json";

#[derive(Serialize, Deserialize)]
pub(crate) struct Synced {
    pub by: String,
    at: u64,
}

pub(crate) fn synced(song: &Path) -> Option<Synced> {
    serde_json::from_str(&std::fs::read_to_string(beside(song, SYNCED)).ok()?).ok()
}

pub(crate) fn mark(song: &Path, by: &str) {
    let at = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let mark = Synced { by: by.to_string(), at };
    if let Err(e) = std::fs::write(beside(song, SYNCED), serde_json::to_vec(&mark).unwrap_or_default()) {
        crate::say!("Could not note who synced {}: {e}", song.display());
    }
}

/// Whose TTML a song has: whoever added it, or the owner for one from before that was noted.
pub(crate) fn author(song: &Path) -> String {
    let noted = std::fs::read_to_string(beside(song, AUTHOR)).ok().map(|id| id.trim().to_string());
    noted.filter(|id| !id.is_empty()).unwrap_or_else(|| crate::accounts::OWNER.into())
}

pub(crate) fn wrote(song: &Path, by: &str) {
    if let Err(e) = std::fs::write(beside(song, AUTHOR), by) {
        crate::say!("Could not note who added the TTML of {}: {e}", song.display());
    }
}

/// Takes removed accounts' names off the songs: who synced them, wrote their TTML or added them.
/// Said to be someone removed rather than forgotten, or they would pass for the owner's.
pub(crate) fn erase(folder: &Path, gone: &[String]) {
    let removed = crate::erase::REMOVED;
    for song in crate::library::songs_in(folder) {
        if let Some(mut mark) = synced(&song).filter(|m| gone.contains(&m.by)) {
            mark.by = removed.into();
            let _ = std::fs::write(beside(&song, SYNCED), serde_json::to_vec(&mark).unwrap_or_default());
        }
        if gone.contains(&author(&song)) {
            wrote(&song, removed);
        }
        let added = std::fs::read_to_string(beside(&song, ADDED)).ok().and_then(|t| serde_json::from_str::<Added>(&t).ok());
        if added.is_some_and(|a| gone.contains(&a.by)) {
            note(&song, removed);
        }
        let info = std::fs::read_to_string(beside(&song, VIDEO_INFO)).ok();
        if let Some(mut video) = info.and_then(|t| serde_json::from_str::<Option<crate::video::Video>>(&t).ok()).flatten() {
            if video.by.as_ref().is_some_and(|by| gone.contains(by)) {
                video.by = Some(removed.into());
                let _ = std::fs::write(beside(&song, VIDEO_INFO), serde_json::to_vec(&Some(video)).unwrap_or_default());
            }
        }
    }
}

/* ---------- Asking for work ---------- */

/// Has the work done: at once here when that can be, and otherwise in its turn.
pub(crate) fn request(app: &Arc<App>, who: &Who, file: String, song: PathBuf, kind: Kind) -> Result<(), Failure> {
    let mut inner = app.work.lock();
    if let Some(task) = inner.tasks.iter().find(|t| t.ended.is_none() && t.file == file && t.kind == kind) {
        return match task.who.id == who.id {
            true => Ok(()),
            false => Err(fail(StatusCode::CONFLICT, "Someone else has already asked for this song. It is in the queue.")),
        };
    }
    inner.tasks.retain(|t| !(t.file == file && t.kind == kind));
    let waiting = |t: &&Task| t.ended.is_none() && t.holder.is_none();
    let being_done = inner.tasks.iter().any(|t| t.ended.is_none() && t.holder.is_some() && t.file == file);
    if app.accounts.server_ai() && !inner.free(&[]) && app.server_free() && !being_done && !inner.tasks.iter().any(|t| waiting(&t)) {
        return app.run_here(who, file, song, kind);
    }
    if inner.tasks.iter().filter(waiting).count() >= MOST_WAITING {
        return Err(fail(StatusCode::CONFLICT, "The queue is full. Try again later."));
    }
    let queued = inner.tasks.iter().filter(|t| t.ended.is_none() && t.who.id == who.id).map(|t| t.kind.work()).collect::<Vec<_>>();
    app.accounts.can_pay(who, kind.work(), &queued)?;
    let by = app.accounts.public(&who.id).map_or_else(|| "someone".to_string(), |p| p.said());
    crate::say!("{} of \"{file}\": asked for by {by}, waiting for {}", kind.name(), if app.accounts.server_ai() { "this computer or a lent PC" } else { "a lent PC" });
    let id = crate::accounts::random(16)?;
    inner.tasks.push(Task {
        id,
        file,
        song,
        kind,
        who: who.clone(),
        holder: None,
        stage: "waiting",
        done: 0,
        total: 0,
        refused: Vec::new(),
        error: None,
        since: (Instant::now(), Instant::now()),
        ended: None,
    });
    Ok(())
}

/// Gives this computer the oldest waiting task, when it is free and no lent PC is.
pub(crate) fn dispatch(app: &Arc<App>) {
    crate::exports::dispatch(app);
    let mut inner = app.work.lock();
    if !app.accounts.server_ai() || !app.server_free() {
        return;
    }
    let next = inner.tasks.iter().position(|t| t.ended.is_none() && t.holder.is_none() && !inner.free(&t.refused) && inner.separating(t).is_none());
    let Some(at) = next else { return };
    let task = inner.tasks[at].clone();
    match app.run_here(&task.who, task.file, task.song, task.kind) {
        Ok(()) => {
            inner.tasks.remove(at);
        }
        Err((_, why)) => {
            let task = &mut inner.tasks[at];
            (task.stage, task.error, task.ended) = ("failed", Some(why), Some(Instant::now()));
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Which {
    pub song: Option<String>,
    /// Only the karaoke job, or only the sync.
    pub karaoke: Option<bool>,
}

impl Which {
    fn means(&self, task: &Task) -> bool {
        self.song.as_deref() == Some(&task.file) && self.karaoke.is_none_or(|k| k == (task.kind == Kind::Karaoke))
    }
}

/// How the asker's queued or lent task for a song stands.
pub(crate) fn view(app: &App, who: &Who, which: &Which) -> Option<Value> {
    let inner = app.work.lock();
    // One still going comes first, and of those the sync.
    let task = inner.tasks.iter().rev().filter(|t| which.means(t) && t.who.id == who.id).min_by_key(|t| (t.ended.is_some(), t.kind != Kind::Sync))?;
    // One waiting for another job's separation shows how far that is.
    let other = (task.holder.is_none() && task.ended.is_none()).then(|| inner.separating(task)).flatten();
    let shown = other.filter(|o| o.stage == "separating").unwrap_or(task);
    let stuck = (shown.holder.is_none() && task.ended.is_none()).then(|| task.refused.clone());
    let by = shown.holder.as_ref().filter(|h| h.account != who.id).and_then(|holder| {
        let person = app.accounts.public(&holder.account)?;
        let specs = inner.lent.iter().find(|l| l.account == holder.account && l.pc == holder.pc).and_then(|l| l.specs.clone());
        Some(json!({ "id": person.id, "name": person.name, "bot": person.bot.is_some(), "picture": person.picture, "specs": specs }))
    });
    let mut said = json!({
        "song": task.file, "stage": shown.stage, "karaoke": task.kind == Kind::Karaoke,
        "done": shown.done, "total": shown.total, "notes": [], "error": task.error, "by": by,
        "server": app.accounts.server_ai(),
    });
    // Asked only once the queue is let go of, as it takes it again.
    drop(inner);
    said["why"] = json!(stuck.and_then(|refused| app.work.why(app, &who.id, &refused, false)));
    Some(said)
}

/// Takes back the asker's own request.
pub(crate) async fn cancel(State(app): State<Arc<App>>, Extension(who): Extension<Who>, Query(which): Query<Which>) -> StatusCode {
    app.work.lock().tasks.retain(|t| !(t.who.id == who.id && which.means(t)));
    StatusCode::NO_CONTENT
}

/* ---------- The lent PC's side ---------- */

#[derive(Deserialize)]
struct Ready {
    slots: usize,
    /// How long the benchmark's sample took.
    seconds: Option<f64>,
    /// The jobs it is still on.
    holding: Vec<String>,
    specs: Option<Specs>,
    /// An older helper doesn't say, and gets no videos.
    #[serde(default)]
    video: bool,
}

fn short(text: String) -> String {
    text.chars().filter(|c| !c.is_control()).take(100).collect()
}

/// A lent PC saying it is there, and taking the oldest task it can when it has room.
async fn next(State(app): State<Arc<App>>, Extension(who): Extension<Who>, computer: Option<Extension<Computer>>, Json(ready): Json<Ready>) -> Response {
    // Only a computer that was set up takes work, so nobody else can speak for one.
    let Some(Extension(computer)) = computer else {
        // An older helper asks with its sign-in. Said once, not every few seconds it asks.
        if app.work.lock().outdated.insert(who.id.clone(), Instant::now()).is_none_or(|at| at.elapsed() >= AROUND) {
            let name = app.accounts.public(&who.id).map_or_else(|| "Someone".into(), |p| p.name);
            crate::say!("{name}'s helper is out of date, so that computer isn't lending. It has to be downloaded again.");
        }
        let mut refused = (StatusCode::FORBIDDEN, "This helper is out of date, so this computer isn't lending. Download the helper again, and set it up on the account page.").into_response();
        refused.extensions_mut().insert(crate::server::Said);
        return refused;
    };
    let who = Who { id: computer.account.clone(), role: crate::accounts::Role::User };
    if let Some(seconds) = ready.seconds.filter(|s| s.is_finite()) {
        app.accounts.measured(&computer.id, seconds);
    }
    // What it is set to, and the job when there is one.
    let answer = |job: Option<Value>| {
        Json(json!({ "on": computer.on, "specs": computer.specs, "tasks": computer.tasks, "job": job })).into_response()
    };
    let specs = ready.specs.map(|s| Specs { cpu: short(s.cpu), gpu: short(s.gpu), memory: short(s.memory), os: short(s.os) });
    let (pc, slots) = (computer.id.clone(), if computer.on { ready.slots.min(MOST_SLOTS) } else { 0 });
    let specs = specs.filter(|_| computer.specs);
    let name = app.accounts.public(&who.id).map_or_else(|| "someone".to_string(), |p| p.said());
    // How quick its real jobs have been, or else what its benchmark says: the sample is two pieces long.
    let pace = computer.pace.or(computer.seconds.map(|s| s / 2.0));
    let here = app.separating_here();
    let mut inner = app.work.lock();
    inner.seen.insert(pc.clone(), Instant::now());
    // Looked at again: it may have been removed while this request was on its way.
    let there = app.accounts.computers(&who.id).iter().any(|c| c.id == pc);
    if !computer.on || !there {
        inner.lent.retain(|l| !(l.account == who.id && l.pc == pc));
        return answer(None);
    }
    if !inner.lent.iter().any(|l| l.account == who.id && l.pc == pc) {
        let has = specs.as_ref().map_or_else(|| "hardware not shown".to_string(), |s| [&s.cpu, &s.gpu, &s.memory, &s.os].iter().filter(|x| !x.is_empty()).map(|x| x.as_str()).collect::<Vec<_>>().join(", "));
        crate::say!("{name}'s PC connected, taking {slots} at once ({has})");
    }
    inner.lent.retain(|l| !(l.account == who.id && l.pc == pc));
    inner.lent.push(Lent { account: who.id.clone(), name: name.clone(), pc: pc.clone(), slots, video: ready.video, heard: Instant::now(), specs: specs.clone(), pace });
    // What it says it isn't on any more, it dropped.
    let dropped = |t: &&mut Task| t.holder.as_ref().is_some_and(|h| h.account == who.id && h.pc == pc) && !ready.holding.contains(&t.id);
    inner.tasks.iter_mut().filter(dropped).for_each(Task::back_to_waiting);
    crate::exports::drop_held(&who.id, Some(&pc), &ready.holding);
    if inner.holding(&who.id, &pc) >= slots {
        return answer(None);
    }
    if ready.video {
        let by = app.accounts.public(&who.id).map_or_else(|| json!({ "name": "someone" }), |p| {
            json!({ "id": p.id, "name": p.name, "bot": p.bot.is_some(), "picture": p.picture, "specs": specs })
        });
        if let Some(job) = crate::exports::take(&who.id, &pc, by) {
            crate::say!("Video of \"{}\": taken by {name}'s PC", job["file"].as_str().unwrap_or_default());
            return answer(Some(job));
        }
    }
    let Some(at) = inner.pick(&pc, pace, here.as_deref()) else { return answer(None) };
    let task = &mut inner.tasks[at];
    task.holder = Some(Holder { account: who.id.clone(), pc, heard: Instant::now() });
    task.stage = "separating";
    crate::say!("{} of \"{}\": taken by {name}'s PC", task.kind.name(), task.file);
    task.since = (Instant::now(), Instant::now());
    // Only what the job takes: nothing about who asked for it.
    answer(Some(json!({ "id": task.id, "file": task.file, "kind": task.kind })))
}

async fn audio_of(
    State(app): State<Arc<App>>,
    Extension(who): Extension<Who>,
    UrlPath(id): UrlPath<String>,
    request: Request,
) -> Result<Response, Failure> {
    let song = match crate::exports::held(&id, &who.id) {
        Some(video) => video.song,
        None => app.work.lock().held(&id, &who.id)?.song.clone(),
    };
    match ServeFile::new(song).oneshot(request).await {
        Ok(response) => Ok(response.into_response()),
        Err(never) => match never {},
    }
}

async fn lyrics_for(State(app): State<Arc<App>>, Extension(who): Extension<Who>, UrlPath(id): UrlPath<String>) -> Result<String, Failure> {
    let song = app.work.lock().held(&id, &who.id)?.song.clone();
    let lyrics = lyrics_of(&song).ok_or_else(|| fail(StatusCode::NOT_FOUND, "This song has no lyrics."))?;
    std::fs::read_to_string(lyrics).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))
}

#[derive(Deserialize)]
struct Far {
    stage: String,
    done: usize,
    total: usize,
}

async fn progress(
    State(app): State<Arc<App>>,
    Extension(who): Extension<Who>,
    UrlPath(id): UrlPath<String>,
    Json(far): Json<Far>,
) -> Result<StatusCode, Failure> {
    if crate::exports::far(&id, &who.id, far.stage == "encoding", far.done.min(100) as u8) {
        // Still there, though too busy to ask for more.
        app.work.lock().lent.iter_mut().filter(|l| l.account == who.id).for_each(|l| l.heard = Instant::now());
        return Ok(StatusCode::NO_CONTENT);
    }
    let mut inner = app.work.lock();
    let task = inner.held(&id, &who.id)?;
    let timed = (far.stage != "separating").then(|| task.pace()).flatten();
    let Some(holder) = task.holder.as_mut() else { return Ok(StatusCode::GONE) };
    holder.heard = Instant::now();
    let pc = holder.pc.clone();
    let stage = ["downloading", "separating", "finding", "aligning"].into_iter().find(|s| *s == far.stage).unwrap_or("separating");
    if stage != task.stage {
        crate::say!("{} of \"{}\": {stage} (after {:.1} s of {})", task.kind.name(), task.file, task.since.1.elapsed().as_secs_f64(), task.stage);
        task.since.1 = Instant::now();
    }
    task.stage = stage;
    (task.done, task.total) = (far.done.min(100_000), far.total.min(100_000));
    // Still there, though too busy to ask for more.
    inner.lent.iter_mut().filter(|l| l.account == who.id && l.pc == pc).for_each(|l| l.heard = Instant::now());
    drop(inner);
    if let Some(pace) = timed {
        app.accounts.paced(&pc, pace);
    }
    Ok(StatusCode::NO_CONTENT)
}

/// The vocals of a song already separated, so that a PC timing its words doesn't separate it again.
async fn vocals_of(
    State(app): State<Arc<App>>,
    Extension(who): Extension<Who>,
    UrlPath(id): UrlPath<String>,
    request: Request,
) -> Result<Response, Failure> {
    let song = app.work.lock().held(&id, &who.id)?.song.clone();
    if !crate::pipeline::in_stereo(&song) || !beside(&song, VOCALS).is_file() {
        return Err(fail(StatusCode::NOT_FOUND, "This song has not been separated yet."));
    }
    match ServeFile::new(beside(&song, VOCALS)).oneshot(request).await {
        Ok(response) => Ok(response.into_response()),
        Err(never) => match never {},
    }
}

/// The karaoke track a PC got from separating a song for its sync, kept so that nothing separates it again.
async fn track(State(app): State<Arc<App>>, Extension(who): Extension<Who>, UrlPath(id): UrlPath<String>, body: Bytes) -> Result<StatusCode, Failure> {
    blocking(move || {
        let (song, file) = {
            let mut inner = app.work.lock();
            let task = inner.held(&id, &who.id)?;
            if let Some(holder) = task.holder.as_mut() {
                holder.heard = Instant::now();
            }
            (task.song.clone(), task.file.clone())
        };
        if !crate::pipeline::in_stereo(&song) {
            keep_instrumental(&song, &body)?;
            crate::say!("\"{file}\": kept the separated track from a lent PC");
        }
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

#[derive(Deserialize)]
struct Why {
    error: String,
}

async fn failed(
    State(app): State<Arc<App>>,
    Extension(who): Extension<Who>,
    UrlPath(id): UrlPath<String>,
    Json(why): Json<Why>,
) -> Result<StatusCode, Failure> {
    if crate::exports::held(&id, &who.id).is_some() {
        crate::exports::give_back(&id, &who.id, &short(why.error));
        return Ok(StatusCode::NO_CONTENT);
    }
    let mut inner = app.work.lock();
    let task = inner.held(&id, &who.id)?;
    crate::say!("{} of \"{}\": a lent PC couldn't do it: {}", task.kind.name(), task.file, short(why.error.clone()));
    task.refused.extend(task.holder.as_ref().map(|h| h.pc.clone()));
    task.back_to_waiting();
    if task.refused.len() >= TRIES {
        crate::say!("{} of \"{}\": given up after {TRIES} PCs", task.kind.name(), task.file);
        (task.stage, task.error, task.ended) = ("failed", Some(short(why.error)), Some(Instant::now()));
    }
    Ok(StatusCode::NO_CONTENT)
}

/// The words of the lyrics, line by line, as timing them must give them back.
fn words_of(lyrics: &str) -> Vec<Vec<String>> {
    let timed = lrc::parse(lyrics);
    match timed.lines.is_empty() {
        true => lrc::parse_plain(lyrics),
        false => timed.lines.into_iter().map(|line| line.words).collect(),
    }
}

/// Word timings from elsewhere, taken only when they are this song's own words with sensible
/// times. What is kept is written again from what was read, so nothing else gets in.
pub(crate) fn checked_timing(song: &Path, sent: &str) -> Result<String, Failure> {
    let wrong = || fail(StatusCode::UNPROCESSABLE_ENTITY, "Those timings don't match this song's lyrics.");
    let lyrics = lyrics_of(song).and_then(|p| std::fs::read_to_string(p).ok()).ok_or_else(wrong)?;
    let lines = lrc::parse_enhanced(sent);
    let words = words_of(&lyrics);
    if lines.len() != words.len() {
        return Err(wrong());
    }
    let same = lines.iter().zip(&words).all(|(line, words)| line.iter().map(|w| &w.text).eq(words.iter()));
    let sensible = lines.iter().flatten().all(|w| w.begin.is_finite() && w.end.is_finite() && w.begin >= 0.0 && w.end >= w.begin && w.end < 36_000.0);
    if !same || !sensible {
        return Err(wrong());
    }
    Ok(lrc::write_enhanced(&lrc::parse(&lyrics).tags, &lines))
}

/// Keeps the instrumental a lent PC made, when it can have come from this song: as long, and
/// neither it nor what was taken out louder than the song was.
fn keep_instrumental(song: &Path, sent: &[u8]) -> Result<(), Failure> {
    let wrong = || fail(StatusCode::UNPROCESSABLE_ENTITY, "That track doesn't match this song.");
    let broke = |e: anyhow::Error| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}"));
    if !sent.starts_with(b"fLaC") {
        return Err(wrong());
    }
    let part = beside(song, ".lent.flac");
    std::fs::write(&part, sent).map_err(|e| broke(e.into()))?;
    let read = audio::decode_stereo(&part);
    let _ = std::fs::remove_file(&part);
    let track = read.map_err(|_| wrong())?;
    let mix = audio::decode_stereo(song).map_err(broke)?;
    let length = mix[0].len();
    if track[0].len().abs_diff(length) > audio::SAMPLE_RATE / 2 {
        return Err(wrong());
    }
    let taken: Vec<Vec<f32>> = (0..2).map(|c| (0..length).map(|i| mix[c][i] - track[c].get(i).copied().unwrap_or(0.0)).collect()).collect();
    let power = |s: &[f32]| (s.iter().map(|x| x * x).sum::<f32>() / s.len().max(1) as f32).sqrt();
    for c in 0..2 {
        let windows = mix[c].chunks(audio::SAMPLE_RATE).zip(taken[c].chunks(audio::SAMPLE_RATE)).zip(track[c].chunks(audio::SAMPLE_RATE));
        for ((mix, taken), track) in windows {
            let most = power(mix) * 1.5 + 0.02;
            if power(track) > most || power(taken) > most {
                return Err(wrong());
            }
        }
    }
    let mono: Vec<f32> = taken[0].iter().zip(&taken[1]).map(|(l, r)| 0.5 * (l + r)).collect();
    audio::write_mono(&beside(song, VOCALS), &mono).map_err(broke)?;
    audio::write_instrumental(&beside(song, INSTRUMENTAL), &mix, [&taken[0], &taken[1]]).map_err(broke)?;
    std::fs::write(beside(song, STEREO), "").map_err(|e| broke(e.into()))
}

/// The files a video is drawn from, beside the song's audio.
fn video_files(motion: &str, censored: bool) -> Vec<&'static str> {
    let mut wanted = vec![OWN, ENHANCED, ".lrc", ".txt", TAGS, TRANSLATIONS, PICTURE];
    // A censored video fills the taken out words from the karaoke track.
    wanted.extend(censored.then_some(crate::library::INSTRUMENTAL));
    match motion {
        "apple" => wanted.push(APPLE),
        "canvas" => wanted.push(CANVAS),
        "video" => wanted.extend([VIDEO, VIDEO_INFO]),
        _ => {}
    }
    wanted
}

/// What a lent PC needs for a video it has taken: the choices, and which files there are.
/// Nothing about who asked, and no keys or cookies.
async fn files(Extension(who): Extension<Who>, UrlPath(id): UrlPath<String>) -> Result<Json<Value>, Failure> {
    blocking(move || {
        let video = crate::exports::held(&id, &who.id).ok_or_else(|| fail(StatusCode::GONE, "That job isn't yours any more."))?;
        // A cover still only known by its address is fetched here, so the PC doesn't have to.
        crate::server::keep_picture(&video.song);
        let censored = video.wanted.censors();
        if censored {
            crate::family::karaoke_track(&video.song);
        }
        let there: Vec<&str> = video_files(&video.wanted.motion, censored).into_iter().filter(|s| beside(&video.song, s).is_file()).collect();
        Ok(Json(json!({ "wanted": video.wanted, "files": there })))
    })
    .await
}

async fn one_file(
    Extension(who): Extension<Who>,
    UrlPath((id, suffix)): UrlPath<(String, String)>,
    request: Request,
) -> Result<Response, Failure> {
    let video = crate::exports::held(&id, &who.id).ok_or_else(|| fail(StatusCode::GONE, "That job isn't yours any more."))?;
    // Only the names on the list, so nothing else can be asked for.
    let suffix = video_files(&video.wanted.motion, video.wanted.censors()).into_iter().find(|s| *s == suffix);
    let file = beside(&video.song, suffix.ok_or_else(|| fail(StatusCode::NOT_FOUND, "No such file."))?);
    match ServeFile::new(file).oneshot(request).await {
        Ok(response) => Ok(response.into_response()),
        Err(never) => match never {},
    }
}

/// Seconds from where the chosen lines start to where they end, when the lyrics say.
fn span(song: &Path, first: usize, last: usize) -> Option<f64> {
    let text = crate::library::export(song, "ttml", None).ok()??;
    let lines = crate::ttml::parse(&text).ok()?;
    let chosen = lines.get(first..=last)?;
    let words = || chosen.iter().flat_map(|l| l.words.iter().chain(&l.back));
    let begin = words().map(|w| w.begin).reduce(f64::min)?;
    let end = words().map(|w| w.end).reduce(f64::max)?;
    Some(end - begin)
}

/// A video from someone else's PC, taken only when it is a playable one of the right shape and
/// about the right length. What is kept is written again, so only the picture and sound get in.
fn checked_video(video: &crate::exports::Held, sent: &[u8]) -> Result<Vec<u8>, Failure> {
    let wrong = |why: &str| fail(StatusCode::UNPROCESSABLE_ENTITY, format!("That isn't the video asked for: {why}."));
    let broke = |e: std::io::Error| fail(StatusCode::INTERNAL_SERVER_ERROR, e);
    if sent.len() < 12 || &sent[4..8] != b"ftyp" {
        return Err(wrong("not an MP4"));
    }
    let name = crate::accounts::random(12)?;
    let part = std::env::temp_dir().join(format!("alignlyrics-lent-{name}.mp4"));
    let clean = std::env::temp_dir().join(format!("alignlyrics-lent-{name}-clean.mp4"));
    let checked = (|| {
        std::fs::write(&part, sent).map_err(broke)?;
        let probe = std::process::Command::new("ffprobe")
            .args(["-v", "error", "-protocol_whitelist", "file", "-f", "mov", "-show_entries"])
            .args(["stream=codec_type,codec_name,width,height:format=duration", "-of", "json"])
            .arg(&part)
            .output()
            .map_err(broke)?;
        let said: Value = serde_json::from_slice(&probe.stdout).unwrap_or_default();
        let picture = said["streams"].as_array().and_then(|s| s.iter().find(|s| s["codec_type"] == "video"));
        let picture = picture.ok_or_else(|| wrong("it has no picture"))?;
        let height = if video.wanted.format == "card" { 1632 } else { 1920 };
        if picture["codec_name"] != "h264" || picture["width"] != 1080 || picture["height"] != height {
            return Err(wrong("the picture is the wrong kind or size"));
        }
        let long: f64 = said["format"]["duration"].as_str().and_then(|d| d.parse().ok()).ok_or_else(|| wrong("it has no length"))?;
        let expected = span(&video.song, video.wanted.first, video.wanted.last);
        if !(0.3..=96.0).contains(&long) || expected.is_some_and(|e| long < e - 3.0 || long > e + 5.0) {
            return Err(wrong("it is the wrong length"));
        }
        // Read through once, so a file that breaks off part way is found.
        let made = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-xerror", "-nostdin", "-y", "-protocol_whitelist", "file", "-f", "mov", "-i"])
            .arg(&part)
            .args(["-map", "0:v:0", "-map", "0:a:0?", "-c", "copy", "-map_metadata", "-1", "-movflags", "+faststart"])
            .arg(&clean)
            .status()
            .map_err(broke)?;
        if !made.success() {
            return Err(wrong("it can't be read through"));
        }
        std::fs::read(&clean).map_err(broke)
    })();
    let _ = (std::fs::remove_file(&part), std::fs::remove_file(&clean));
    checked
}

/// A lent PC handing in its work.
async fn done(
    State(app): State<Arc<App>>,
    Extension(who): Extension<Who>,
    UrlPath(id): UrlPath<String>,
    body: Bytes,
) -> Result<StatusCode, Failure> {
    // One hand-in of a job at a time, so it is rewarded once.
    static HANDING_IN: std::sync::Mutex<std::collections::BTreeSet<String>> = std::sync::Mutex::new(std::collections::BTreeSet::new());
    struct Claim(String);
    impl Drop for Claim {
        fn drop(&mut self) {
            HANDING_IN.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0);
        }
    }
    if !HANDING_IN.lock().unwrap_or_else(|e| e.into_inner()).insert(id.clone()) {
        return Err(fail(StatusCode::CONFLICT, "That job is already being handed in."));
    }
    let claim = Claim(id.clone());
    blocking(move || {
        let _claim = claim;
        if let Some(video) = crate::exports::held(&id, &who.id) {
            let checked = checked_video(&video, &body).and_then(|mp4| {
                crate::exports::hand_in(&id, &who.id, &mp4).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))
            });
            if let Err((_, why)) = &checked {
                crate::exports::give_back(&id, &who.id, why);
            }
            checked?;
            app.accounts.shared_work(&who.id, &video.asker, video.took);
            // A PC drawing its own owner's video, or their bot's, earns nothing.
            if app.accounts.payer(&video.asker) != app.accounts.payer(&who.id) {
                app.accounts.reward(&who.id);
            }
            return Ok(StatusCode::NO_CONTENT);
        }
        let (song, kind, asker) = {
            let mut inner = app.work.lock();
            let task = inner.held(&id, &who.id)?;
            // Checking takes a moment, which is not silence.
            if let Some(holder) = task.holder.as_mut() {
                holder.heard = Instant::now();
            }
            let timed = (task.kind == Kind::Karaoke).then(|| task.pace()).flatten().zip(task.holder.as_ref().map(|h| h.pc.clone()));
            if let Some((pace, pc)) = timed {
                app.accounts.paced(&pc, pace);
            }
            (task.song.clone(), task.kind, task.who.clone())
        };
        let kept = match kind {
            // A sync is written only below, once the job is seen to be held still.
            Kind::Sync => checked_timing(&song, &String::from_utf8_lossy(&body)).map(Some),
            Kind::Karaoke => keep_instrumental(&song, &body).map(|()| None),
        };
        let mut inner = app.work.lock();
        let task = inner.held(&id, &who.id)?;
        let kept = kept.and_then(|timing| match timing {
            Some(timing) => std::fs::write(beside(&song, ENHANCED), timing).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e)),
            None => Ok(()),
        });
        if let Err(e) = kept {
            crate::say!("{} of \"{}\": the result was refused: {}", task.kind.name(), task.file, e.1);
            task.refused.extend(task.holder.as_ref().map(|h| h.pc.clone()));
            task.back_to_waiting();
            if task.refused.len() >= TRIES {
                (task.stage, task.error, task.ended) = ("failed", Some(e.1.clone()), Some(Instant::now()));
            }
            return Err(e);
        }
        if kind == Kind::Sync {
            mark(&song, &asker.id);
        }
        (task.stage, task.ended) = ("done", Some(Instant::now()));
        app.accounts.shared_work(&who.id, &asker.id, task.since.0.elapsed());
        crate::say!("{} of \"{}\": done by a lent PC in {:.1} s", task.kind.name(), task.file, task.since.0.elapsed().as_secs_f64());
        // Paid for only now that there is something to show.
        match app.accounts.charge(&asker, kind.work()) {
            Ok(Some(charge)) => charge.keep(),
            Ok(None) => {}
            Err((_, why)) => crate::say!("A lent PC's work was not charged: {why}"),
        }
        if app.accounts.payer(&asker.id) != app.accounts.payer(&who.id) {
            app.accounts.reward(&who.id);
        }
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/* ---------- Songs that members add ---------- */

// The computer's owner keeps what they like. What a member adds is kept as Opus, up to a limit.

const ADDED: &str = ".added.json";

#[derive(Serialize, Deserialize)]
struct Added {
    by: String,
}

/// The size of the video an account uploaded for a song, or nothing.
fn uploaded(app_video: &Path, by: &str) -> u64 {
    let info = std::fs::read_to_string(beside(app_video, VIDEO_INFO)).ok();
    let video = info.and_then(|t| serde_json::from_str::<Option<crate::video::Video>>(&t).ok()).flatten();
    match video.and_then(|v| v.by) {
        Some(theirs) if theirs == by => beside(app_video, VIDEO).metadata().map_or(0, |m| m.len()),
        _ => 0,
    }
}

/// Whether an account has room for a video of `size` in place of the song's own.
pub(crate) fn room_for_video(app: &App, by: &str, song: &Path, size: u64) -> Result<(), Failure> {
    let fits = by == OWNER || used(app, by).saturating_sub(uploaded(song, by)) + size <= app.accounts.storage();
    fits.then_some(()).ok_or_else(|| full(app))
}

/// How many bytes of audio and uploaded video an account has added.
fn used(app: &App, by: &str) -> u64 {
    let theirs = |song: &Path| {
        let added = std::fs::read_to_string(beside(song, ADDED)).ok().and_then(|t| serde_json::from_str::<Added>(&t).ok());
        added.is_some_and(|a| a.by == by)
    };
    let songs = app.songs().unwrap_or_default();
    let audio: u64 = songs.iter().filter(|s| theirs(&s.path)).filter_map(|s| s.path.metadata().ok()).map(|m| m.len()).sum();
    audio + songs.iter().map(|s| uploaded(&s.path, by)).sum::<u64>()
}

fn full(app: &App) -> Failure {
    let megabytes = app.accounts.storage() >> 20;
    fail(StatusCode::INSUFFICIENT_STORAGE, format!("Your {megabytes} MB of storage is full. Ask the admin for more."))
}

fn note(song: &Path, by: &str) {
    let added = serde_json::to_vec(&Added { by: by.to_string() }).unwrap_or_default();
    if let Err(e) = std::fs::write(beside(song, ADDED), added) {
        crate::say!("Could not note who added {}: {e}", song.display());
    }
}

/// Lets a member's upload through only as Opus and within their room, and notes whose it is.
pub(crate) fn may_add(app: &App, who: &Who, song: &Path, audio: &[u8]) -> Result<(), Failure> {
    // What a bot adds is its manager's, and takes their room.
    let by = app.accounts.payer(&who.id);
    if by == OWNER {
        return Ok(());
    }
    let opus = song.extension().is_some_and(|e| e.eq_ignore_ascii_case("opus"))
        && audio.starts_with(b"OggS")
        && audio[..audio.len().min(128)].windows(8).any(|w| w == b"OpusHead");
    if !opus {
        let why = "Songs you add are kept as Opus. Add an .opus file, or use the helper app, which converts it for you.";
        return Err(fail(StatusCode::UNSUPPORTED_MEDIA_TYPE, why));
    }
    if used(app, &by) + audio.len() as u64 > app.accounts.storage() {
        return Err(full(app));
    }
    Ok(())
}

pub(crate) fn added(app: &App, who: &Who, song: &Path) {
    let by = app.accounts.payer(&who.id);
    if by != OWNER {
        note(song, &by);
    }
}

pub(crate) fn has_room(app: &App, who: &Who) -> Result<(), Failure> {
    let by = app.accounts.payer(&who.id);
    (by == OWNER || used(app, &by) < app.accounts.storage()).then_some(()).ok_or_else(|| full(app))
}

/// Turns a song a member just downloaded here into Opus, and counts it against their room.
/// Gives the file's new name.
pub(crate) fn shrink(app: &App, by: &str, file: &str) -> Result<String, Failure> {
    let song = app.song(file)?;
    let to = song.with_extension("opus");
    if to != song {
        let run = |codec: &[&str]| {
            let status = std::process::Command::new("ffmpeg")
                .args(["-v", "error", "-nostdin", "-y", "-i"])
                .arg(&song)
                .args(["-map", "0:a:0", "-map_metadata", "0"])
                .args(codec)
                .arg(&to)
                .status();
            status.is_ok_and(|s| s.success())
        };
        // Opus in another wrapper only needs rewrapping.
        if !run(&["-c:a", "copy"]) && !run(&["-c:a", "libopus", "-b:a", "160k"]) {
            let _ = std::fs::remove_file(&to);
            let _ = std::fs::remove_file(&song);
            return Err(fail(StatusCode::INTERNAL_SERVER_ERROR, "Could not convert the song to Opus."));
        }
        std::fs::remove_file(&song).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    }
    let size = to.metadata().map_or(0, |m| m.len());
    if used(app, by) + size > app.accounts.storage() {
        let _ = std::fs::remove_file(&to);
        return Err(full(app));
    }
    note(&to, by);
    Ok(to.file_name().unwrap_or_default().to_string_lossy().into_owned())
}

/* ---------- Lyrics that are already synced ---------- */

/// An artist and title as they compare: without "feat." and the like, or punctuation. Words that
/// make it another version, such as "remix", stay.
fn plain(text: &str) -> String {
    let mut text = text.to_lowercase();
    for (open, close) in [('(', ')'), ('[', ']')] {
        while let Some((start, end)) = text.find(open).and_then(|s| Some((s, s + text[s..].find(close)?))) {
            let inside = &text[start + 1..end];
            let guests = ["feat", "ft.", "ft ", "with "].iter().any(|w| inside.starts_with(w));
            let inside = if guests { String::new() } else { format!(" {inside} ") };
            text.replace_range(start..=end, &inside);
        }
    }
    for word in [" feat. ", " feat ", " ft. ", " ft ", " featuring "] {
        if let Some(at) = text.find(word) {
            text.truncate(at);
        }
    }
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

/// Whether two file names, "Artist - Title", are the same song by at least one of the same artists.
fn same_name(a: &str, b: &str) -> bool {
    let split = |name: &str| {
        let (artists, title) = name.split_once(" - ").unwrap_or(("", name));
        let artists: Vec<String> = artists.split([',', '&', ';']).map(plain).filter(|a| !a.is_empty()).collect();
        (artists, plain(title))
    };
    let ((ours, title), (theirs, other)) = (split(a), split(b));
    !title.is_empty() && title == other && (ours.is_empty() && theirs.is_empty() || ours.iter().any(|a| theirs.contains(a)))
}

/// Seconds, as ffprobe reads them.
pub(crate) fn length(song: &Path) -> Option<f64> {
    let out = std::process::Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "format=duration", "-of", "default=nw=1:nk=1"])
        .arg(song)
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

/// Another copy of this song in the library that has synced lyrics: a different version, told by
/// its length, doesn't count.
fn twin(app: &App, song: &Path) -> Option<PathBuf> {
    let fixes = crate::details::Fixes::load(app);
    let name = |p: &Path| crate::details::shown_name(&fixes, p);
    let ours = name(song);
    let long = length(song)?;
    let synced = |p: &Path| beside(p, ENHANCED).is_file() || beside(p, OWN).is_file();
    let all = app.songs().ok()?;
    let mut alike = all.iter().map(|s| &s.path).filter(|p| *p != song && synced(p) && same_name(&ours, &name(p)));
    alike.find(|p| length(p).is_some_and(|other| (other - long).abs() <= 3.0)).cloned()
}

fn who_synced(app: &App, song: &Path) -> Option<String> {
    app.accounts.public(&synced(song)?.by).map(|p| p.said())
}

async fn elsewhere(State(app): State<Arc<App>>, UrlPath(file): UrlPath<String>) -> Result<Json<Value>, Failure> {
    blocking(move || {
        let song = app.song(&file)?;
        let Some(other) = twin(&app, &song) else { return Ok(Json(Value::Null)) };
        let text = [ENHANCED, OWN].iter().find_map(|s| std::fs::read_to_string(beside(&other, s)).ok()).unwrap_or_default();
        let lines: Vec<String> = lrc::parse_enhanced(&text).iter().take(6).map(|l| l.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ")).collect();
        let name = crate::details::shown_name(&crate::details::Fixes::load(&app), &other);
        Ok(Json(json!({ "name": name, "by": who_synced(&app, &other), "lines": lines })))
    })
    .await
}

/// Takes the other copy's synced lyrics for this one. Free, and nothing of this song's is replaced.
async fn reuse(State(app): State<Arc<App>>, UrlPath(file): UrlPath<String>) -> Result<StatusCode, Failure> {
    blocking(move || {
        let song = app.song(&file)?;
        let other = twin(&app, &song).ok_or_else(|| fail(StatusCode::NOT_FOUND, "Those lyrics are gone."))?;
        let mut timed = false;
        for suffix in [ENHANCED, OWN] {
            let (from, to) = (beside(&other, suffix), beside(&song, suffix));
            if from.is_file() && !to.exists() {
                timed |= suffix == ENHANCED;
                std::fs::copy(from, to).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
                if suffix == OWN {
                    wrote(&song, &author(&other));
                }
            }
        }
        // Who synced it changes only when their sync came with it.
        if let Some(mark) = synced(&other).filter(|_| timed) {
            self::mark(&song, &mark.by);
        }
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// Keeps a sync made on someone's own PC. It never takes the place of another person's.
async fn save(
    State(app): State<Arc<App>>,
    Extension(who): Extension<Who>,
    UrlPath(file): UrlPath<String>,
    body: String,
) -> Result<StatusCode, Failure> {
    blocking(move || {
        let song = app.song(&file)?;
        let to = beside(&song, ENHANCED);
        if to.is_file() && !who.owner() && synced(&song).is_none_or(|s| s.by != who.id) {
            return Err(fail(StatusCode::CONFLICT, "The server already has a sync of this song."));
        }
        let timing = checked_timing(&song, &body)?;
        std::fs::write(to, timing).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        mark(&song, &who.id);
        Ok(StatusCode::CREATED)
    })
    .await
}

pub(crate) fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/api/work/next", post(next))
        .route("/api/work/{id}/audio", get(audio_of))
        .route("/api/work/{id}/files", get(files))
        .route("/api/work/{id}/files/{suffix}", get(one_file))
        .route("/api/work/{id}/lyrics", get(lyrics_for))
        .route("/api/work/{id}/progress", post(progress))
        .route("/api/work/{id}/fail", post(failed))
        .route("/api/work/{id}/vocals", get(vocals_of))
        .route("/api/work/{id}/track", post(track).layer(DefaultBodyLimit::max(MOST_RESULT)))
        .route("/api/work/{id}/done", post(done).layer(DefaultBodyLimit::max(MOST_RESULT)))
        .route("/api/songs/{song}/elsewhere", get(elsewhere).post(reuse))
        .route("/api/songs/{song}/save-timing", post(save))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_same_song_by_another_name() {
        assert!(same_name("Hyperpup, Kasane Teto - RAW MEAT", "Hyperpup - Raw Meat (feat. Kasane Teto)"));
        assert!(same_name("A & B - Song [ft. C]", "B - song ft. D"));
        assert!(!same_name("A - Song", "A - Song (Remix)"));
        assert!(!same_name("A - Song", "B - Song"));
    }

    #[test]
    fn takes_only_this_songs_words() {
        let folder = std::env::temp_dir().join(format!("alignlyrics-work-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let song = folder.join("A - B.opus");
        std::fs::write(folder.join("A - B.lrc"), "[00:01.00]hello there\n[00:04.00]bye\n").unwrap();
        let good = "[00:01.00]<00:01.00>hello <00:01.50>there<00:02.00>\n[00:04.00]<00:04.00>bye<00:05.00>\n";
        assert_eq!(checked_timing(&song, good).unwrap(), good);
        for bad in [good.replace("there", "THEIR"), good.replace("bye<00:05.00>", "bye<00:03.00>"), "[00:01.00]<00:01.00>hello<00:02.00>\n".into()] {
            assert!(checked_timing(&song, &bad).is_err(), "{bad}");
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    fn lent(account: &str, pace: Option<f64>) -> Lent {
        Lent { account: account.into(), name: account.into(), pc: account.into(), slots: 1, video: false, heard: Instant::now(), specs: None, pace }
    }

    fn waiting(id: &str, song: &str, kind: Kind) -> Task {
        Task {
            id: id.into(),
            file: song.into(),
            song: std::env::temp_dir().join("alignlyrics-no-such-song").join(song),
            kind,
            who: Who { id: "asker".into(), role: crate::accounts::Role::User },
            holder: None,
            stage: "waiting",
            done: 0,
            total: 0,
            refused: Vec::new(),
            error: None,
            since: (Instant::now(), Instant::now()),
            ended: None,
        }
    }

    #[test]
    fn faster_pcs_get_first_go() {
        let mut inner = Inner { lent: vec![lent("slow", Some(300.0)), lent("fast", Some(20.0))], ..Inner::default() };
        inner.tasks.push(waiting("1", "a.opus", Kind::Sync));
        assert_eq!(inner.pick("slow", Some(300.0), None), None);
        assert_eq!(inner.pick("fast", Some(20.0), None), Some(0));
        // A second job is the slow one's, as the fast one only has room for one.
        inner.tasks.push(waiting("2", "b.opus", Kind::Sync));
        assert_eq!(inner.pick("slow", Some(300.0), None), Some(1));
        // Nobody waits for ever for a faster PC.
        inner.tasks.truncate(1);
        let Some(earlier) = Instant::now().checked_sub(KEPT_FOR_FASTER) else { return };
        inner.tasks[0].since.0 = earlier;
        assert_eq!(inner.pick("slow", Some(300.0), None), Some(0));
        // One not timed yet goes first, and ones about as quick as each other don't wait.
        assert!(quicker(None, Some(20.0)) && !quicker(Some(20.0), None) && !quicker(Some(19.0), Some(20.0)));
    }

    #[test]
    fn a_song_being_separated_is_not_started_twice() {
        let mut inner = Inner::default();
        inner.tasks.push(waiting("1", "a.opus", Kind::Sync));
        inner.tasks.push(waiting("2", "a.opus", Kind::Karaoke));
        inner.tasks[0].holder = Some(Holder { account: "one".into(), pc: "one".into(), heard: Instant::now() });
        assert_eq!(inner.pick("two", None, None), None);
        inner.tasks.remove(0);
        assert_eq!(inner.pick("two", None, Some("a.opus")), None);
        assert_eq!(inner.pick("two", None, None), Some(0));
    }

    #[test]
    fn one_pc_failing_leaves_its_owners_other_pcs() {
        let mut inner = Inner::default();
        inner.lent.push(Lent { account: "len".into(), name: "len".into(), pc: "deck".into(), slots: 1, video: false, heard: Instant::now(), specs: None, pace: None });
        inner.tasks.push(waiting("1", "a.opus", Kind::Sync));
        inner.tasks[0].refused.push("desktop".into());
        assert!(inner.free(&inner.tasks[0].refused));
        assert_eq!(inner.pick("deck", None, None), Some(0));
        assert_eq!(inner.pick("desktop", None, None), None);
    }
}
