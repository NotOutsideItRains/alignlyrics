//! Corrections people make to song details, shown to everyone on this server.
//!
//! What a service calls a song is often wrong or written oddly. A fix is kept here by the song's
//! ids and laid over what the service or the file name says. Neither audio files nor file names
//! change, and nothing is sent back to the service.
use crate::accounts::Who;
use crate::pipeline::beside;
use crate::server::{blocking, fail, App, Failure};
use axum::{
    body::Bytes,
    extract::{Path as UrlPath, Query, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Extension, Json, Router,
};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

/// Beside a library song: the id the service it came from knows it by.
pub const SOURCE: &str = ".source";
const COVERS: &str = "/api/details/cover/";
const LARGEST_PICTURE: usize = 10 * 1024 * 1024;
/// Older versions kept for undo.
const HISTORY: usize = 20;
const MOST: usize = 20_000;
/// Chosen covers kept on disk.
const MOST_COVERS: usize = 5_000;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub(crate) struct Details {
    pub title: String,
    pub artists: String,
    #[serde(default)]
    pub album: String,
    #[serde(default)]
    pub year: Option<u16>,
    /// A picture uploaded here, as its address. None leaves the song's own cover.
    #[serde(default)]
    pub cover: Option<String>,
    #[serde(default)]
    pub explicit: Option<bool>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
struct Version {
    details: Details,
    by: String,
    at: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
struct Entry {
    /// `yt:<video>`, a music server id, or `file:<library file>`.
    ids: Vec<String>,
    /// Oldest first; the last one is what shows.
    versions: Vec<Version>,
}

#[derive(Serialize, Deserialize, Default)]
struct Store {
    songs: Vec<Entry>,
}

/// Every fix, ready to look songs up in.
#[derive(Default)]
pub(crate) struct Fixes(HashMap<String, Details>);

impl Fixes {
    pub(crate) fn load(app: &App) -> Fixes {
        // Unreadable fixes only mean songs show as the service names them.
        let store = read(&app.accounts.folder).unwrap_or_default();
        Fixes::of(store)
    }

    fn of(store: Store) -> Fixes {
        let mut all = HashMap::new();
        for entry in store.songs {
            let Some(last) = entry.versions.last() else { continue };
            for id in entry.ids {
                all.insert(id, last.details.clone());
            }
        }
        Fixes(all)
    }

    pub(crate) fn get(&self, id: &str) -> Option<&Details> {
        match id.strip_prefix("lib:") {
            Some(file) => self.0.get(&file_key(file)),
            None => self.0.get(id),
        }
    }

    /// The fix for a library song: its own, or else one made for the song it was imported as.
    pub(crate) fn song(&self, song: &Path) -> Option<&Details> {
        let file = song.file_name()?.to_str()?;
        self.0.get(&file_key(file)).or_else(|| self.0.get(&source_of(song)?))
    }
}

fn file_key(file: &str) -> String {
    format!("file:{file}")
}

/// The id a library song was imported as.
pub(crate) fn source_of(song: &Path) -> Option<String> {
    let id = std::fs::read_to_string(beside(song, SOURCE)).ok()?;
    Some(id.trim().to_string()).filter(|id| !id.is_empty())
}

/// What a library song is called now, as "Artist - Title": the fix, or else its file name.
pub(crate) fn shown_name(fixes: &Fixes, song: &Path) -> String {
    match fixes.song(song) {
        Some(d) if d.artists.is_empty() => d.title.clone(),
        Some(d) => format!("{} - {}", d.artists, d.title),
        None => song.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
    }
}

fn lock() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

fn broken(e: impl std::fmt::Display) -> Failure {
    fail(StatusCode::INTERNAL_SERVER_ERROR, format!("Could not read or keep the song details: {e}"))
}

fn read(folder: &Path) -> Result<Store, Failure> {
    match std::fs::read_to_string(folder.join("details.json")) {
        // A damaged file stops here, so it is never written over.
        Ok(text) => serde_json::from_str(&text).map_err(broken),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Store::default()),
        Err(e) => Err(broken(e)),
    }
}

fn change<T>(app: &App, with: impl FnOnce(&mut Store) -> Result<T, Failure>) -> Result<T, Failure> {
    let _one = lock();
    let folder = &app.accounts.folder;
    let mut store = read(folder)?;
    let out = with(&mut store)?;
    let part = folder.join("details.json.part");
    std::fs::create_dir_all(folder)
        .and_then(|()| std::fs::write(&part, serde_json::to_vec(&store)?))
        .and_then(|()| std::fs::rename(&part, folder.join("details.json")))
        .map_err(broken)?;
    Ok(out)
}

/// Takes removed accounts' names off the fixes they made. The fixes stay.
pub(crate) fn erase(app: &App, gone: &[String]) -> Result<(), Failure> {
    change(app, |store| {
        for version in store.songs.iter_mut().flat_map(|e| &mut e.versions).filter(|v| gone.contains(&v.by)) {
            version.by = crate::erase::REMOVED.into();
        }
        Ok(())
    })
}

/// One line of text, cut to size: what one account writes is shown to the others.
fn line(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(200).collect::<String>().trim().to_string()
}

fn covers(app: &App) -> PathBuf {
    app.accounts.folder.join("covers")
}

/// The file behind a cover's address, if it is one of ours.
pub(crate) fn cover_file(app: &App, address: &str) -> Option<PathBuf> {
    let name = address.strip_prefix(COVERS)?;
    let hash = name.strip_suffix(".jpg")?;
    let ours = hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit());
    ours.then(|| covers(app).join(name)).filter(|p| p.is_file())
}

/// Which song is meant: an id from a service, a library file, or both.
#[derive(Deserialize, Default)]
struct Which {
    id: Option<String>,
    file: Option<String>,
}

/// The keys a song's fix is found by. The first is the one for what was asked about.
fn keys(app: &App, which: &Which) -> Result<Vec<String>, Failure> {
    let mut keys = vec![];
    let id = which.id.as_deref().filter(|id| !id.is_empty());
    let file = which.file.as_deref().or_else(|| id?.strip_prefix("lib:")).filter(|f| !f.is_empty());
    if let Some(file) = file {
        // Only a song that is in the library.
        let song = app.song(file)?;
        keys.push(file_key(file));
        keys.extend(source_of(&song));
    }
    if let Some(id) = id.filter(|id| !id.starts_with("lib:")) {
        if id.len() > 300 || id.starts_with("file:") || id.chars().any(char::is_control) {
            return Err(fail(StatusCode::BAD_REQUEST, "That isn't a song."));
        }
        keys.push(id.to_string());
    }
    keys.dedup();
    if keys.is_empty() {
        return Err(fail(StatusCode::BAD_REQUEST, "That isn't a song."));
    }
    Ok(keys)
}

fn find(store: &Store, keys: &[String]) -> Option<usize> {
    keys.iter().find_map(|key| store.songs.iter().position(|e| e.ids.contains(key)))
}

/// The explicit mark was just set by hand, which outranks an earlier correction of it.
pub(crate) fn forget_explicit(app: &App, song: &Path) -> Result<(), Failure> {
    if Fixes::load(app).song(song).and_then(|d| d.explicit).is_none() {
        return Ok(());
    }
    let Some(file) = song.file_name().and_then(|f| f.to_str()) else { return Ok(()) };
    let keys: Vec<String> = [Some(file_key(file)), source_of(song)].into_iter().flatten().collect();
    change(app, |store| {
        if let Some(last) = find(store, &keys).and_then(|at| store.songs[at].versions.last_mut()) {
            last.details.explicit = None;
        }
        Ok(())
    })
}

#[derive(Serialize)]
struct Standing {
    details: Option<Details>,
    /// Who made the fix that shows.
    by: Option<String>,
    can_undo: bool,
}

fn standing(app: &App, who: &Who, entry: Option<&Entry>) -> Standing {
    let last = entry.and_then(|e| e.versions.last());
    Standing {
        details: last.map(|v| v.details.clone()),
        by: last.and_then(|v| app.accounts.public(&v.by)).map(|p| p.said()),
        can_undo: last.is_some_and(|v| who.owner() || v.by == who.id),
    }
}

async fn show(State(app): State<Arc<App>>, Extension(who): Extension<Who>, Query(which): Query<Which>) -> Result<Json<Standing>, Failure> {
    blocking(move || {
        let keys = keys(&app, &which)?;
        let store = read(&app.accounts.folder)?;
        Ok(Json(standing(&app, &who, find(&store, &keys).map(|at| &store.songs[at]))))
    })
    .await
}

#[derive(Deserialize)]
struct Wanted {
    #[serde(flatten)]
    which: Which,
    #[serde(flatten)]
    details: Details,
}

fn checked(app: &App, details: Details) -> Result<Details, Failure> {
    let cover = details.cover.filter(|c| !c.is_empty());
    if cover.as_deref().is_some_and(|c| cover_file(app, c).is_none()) {
        return Err(fail(StatusCode::BAD_REQUEST, "Upload that picture again."));
    }
    let out = Details {
        title: line(&details.title),
        artists: line(&details.artists),
        album: line(&details.album),
        year: details.year,
        cover,
        explicit: details.explicit,
    };
    if out.title.is_empty() {
        return Err(fail(StatusCode::BAD_REQUEST, "A song needs a title."));
    }
    if out.year.is_some_and(|y| !(1000..=2999).contains(&y)) {
        return Err(fail(StatusCode::BAD_REQUEST, "Give the year as four digits."));
    }
    Ok(out)
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Puts a new version on a song's entry, joining the ids it is now known by.
fn keep(store: &mut Store, keys: &[String], version: Version) -> Result<usize, Failure> {
    let at = match find(store, keys) {
        Some(at) => at,
        None if store.songs.len() < MOST => {
            store.songs.push(Entry { ids: vec![], versions: vec![] });
            store.songs.len() - 1
        }
        None => return Err(fail(StatusCode::INSUFFICIENT_STORAGE, "Too many songs have been corrected.")),
    };
    // An id belongs to one song.
    for (other, entry) in store.songs.iter_mut().enumerate() {
        if other != at {
            entry.ids.retain(|id| !keys.contains(id));
        }
    }
    let entry = &mut store.songs[at];
    for key in keys {
        if !entry.ids.contains(key) {
            entry.ids.push(key.clone());
        }
    }
    entry.versions.push(version);
    // Past the limit, one account's saves in a row go first, so nobody pushes out others' work.
    while entry.versions.len() > HISTORY {
        let own = entry.versions.windows(2).position(|pair| pair[0].by == pair[1].by);
        entry.versions.remove(own.unwrap_or(0));
    }
    Ok(at)
}

async fn save(State(app): State<Arc<App>>, Extension(who): Extension<Who>, Json(wanted): Json<Wanted>) -> Result<Json<Standing>, Failure> {
    blocking(move || {
        let keys = keys(&app, &wanted.which)?;
        let details = checked(&app, wanted.details)?;
        change(&app, |store| {
            let at = keep(store, &keys, Version { details, by: who.id.clone(), at: now() })?;
            Ok(Json(standing(&app, &who, Some(&store.songs[at]))))
        })
    })
    .await
}

/// Takes back the last change, leaving the one before it, or the song as the service names it.
async fn undo(State(app): State<Arc<App>>, Extension(who): Extension<Who>, Query(which): Query<Which>) -> Result<Json<Standing>, Failure> {
    blocking(move || {
        let keys = keys(&app, &which)?;
        change(&app, |store| {
            let at = find(store, &keys).ok_or_else(|| fail(StatusCode::NOT_FOUND, "There is nothing to undo."))?;
            if !standing(&app, &who, Some(&store.songs[at])).can_undo {
                return Err(fail(StatusCode::FORBIDDEN, "Only the owner or whoever made this change can undo it."));
            }
            store.songs[at].versions.pop();
            if store.songs[at].versions.is_empty() {
                store.songs.remove(at);
                return Ok(Json(standing(&app, &who, None)));
            }
            Ok(Json(standing(&app, &who, Some(&store.songs[at]))))
        })
    })
    .await
}

/// Every fix by id, for songs a page had already remembered.
async fn all(State(app): State<Arc<App>>) -> Result<Json<HashMap<String, Details>>, Failure> {
    blocking(move || Ok(Json(Fixes::load(&app).0))).await
}

/// The ffmpeg format of a picture, by how it starts. Anything else is not handed to ffmpeg, which
/// would open it as whatever it claimed to be.
fn picture_kind(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        [0xFF, 0xD8, 0xFF, ..] => Some("jpeg_pipe"),
        [0x89, b'P', b'N', b'G', ..] => Some("png_pipe"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("webp_pipe"),
        _ => None,
    }
}

#[derive(Serialize)]
struct Picture {
    cover: String,
}

/// Keeps a picture someone chose as a cover, cut square and re-encoded.
async fn upload(State(app): State<Arc<App>>, body: Bytes) -> Result<Json<Picture>, Failure> {
    blocking(move || {
        let kind = picture_kind(&body)
            .filter(|_| body.len() <= LARGEST_PICTURE)
            .ok_or_else(|| fail(StatusCode::BAD_REQUEST, "Choose a JPEG, PNG or WebP picture under 10 MB."))?;
        let name = format!("{}.jpg", Sha1::digest(&body).iter().map(|b| format!("{b:02x}")).collect::<String>());
        let folder = covers(&app);
        std::fs::create_dir_all(&folder).map_err(broken)?;
        let kept = folder.join(&name);
        if !kept.is_file() {
            let _one = lock();
            if folder.read_dir().map_err(broken)?.count() >= MOST_COVERS {
                return Err(fail(StatusCode::INSUFFICIENT_STORAGE, "Too many covers have been added."));
            }
            let (from, part) = (folder.join("upload.part"), folder.join("cover.part.jpg"));
            std::fs::write(&from, &body).map_err(broken)?;
            let done = std::process::Command::new("ffmpeg")
                .args(["-v", "error", "-nostdin", "-y", "-max_pixels", crate::audio::MOST_PIXELS, "-f", kind, "-i"])
                .arg(&from)
                .args(["-frames:v", "1", "-vf", "crop='min(iw,ih)':'min(iw,ih)',scale='min(1000,iw)':-2"])
                .arg(&part)
                .status()
                .is_ok_and(|s| s.success());
            let _ = std::fs::remove_file(&from);
            if !done {
                return Err(fail(StatusCode::BAD_REQUEST, "That picture couldn't be read."));
            }
            std::fs::rename(&part, &kept).map_err(broken)?;
        }
        Ok(Json(Picture { cover: format!("{COVERS}{name}") }))
    })
    .await
}

async fn picture(State(app): State<Arc<App>>, UrlPath(name): UrlPath<String>) -> Result<Response, Failure> {
    let path = cover_file(&app, &format!("{COVERS}{name}")).ok_or_else(|| fail(StatusCode::NOT_FOUND, "No such picture."))?;
    let bytes = std::fs::read(path).map_err(broken)?;
    // The name is made from the picture, so it never changes.
    let headers = [(header::CONTENT_TYPE, "image/jpeg"), (header::CACHE_CONTROL, "private, max-age=31536000, immutable")];
    Ok((headers, bytes).into_response())
}

pub(crate) fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/api/details", get(show).put(save).delete(undo))
        .route("/api/details/all", get(all))
        .route("/api/details/cover", post(upload).layer(axum::extract::DefaultBodyLimit::max(32 * 1024 * 1024)))
        .route("/api/details/cover/{name}", get(picture))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(title: &str, by: &str) -> Version {
        Version { details: Details { title: title.into(), artists: "B".into(), ..Details::default() }, by: by.into(), at: 1 }
    }

    #[test]
    fn joins_the_ids_of_one_song() {
        let mut store = Store::default();
        keep(&mut store, &["yt:abc".into()], version("One", "a")).unwrap();
        // The same song, later edited as the library file it became.
        keep(&mut store, &["file:x.opus".into(), "yt:abc".into()], version("Two", "b")).unwrap();
        assert_eq!(store.songs.len(), 1);
        assert_eq!(store.songs[0].versions.len(), 2);
        let fixes = Fixes::of(store);
        assert_eq!(fixes.get("yt:abc").unwrap().title, "Two");
        assert_eq!(fixes.get("lib:x.opus").unwrap().title, "Two");
        assert_eq!(shown_name(&fixes, Path::new("x.opus")), "B - Two");
        assert_eq!(shown_name(&fixes, Path::new("A - Other.opus")), "A - Other");
    }

    #[test]
    fn keeps_a_limited_history() {
        let mut store = Store::default();
        for n in 0..HISTORY + 5 {
            keep(&mut store, &["7".into()], version(&n.to_string(), "a")).unwrap();
        }
        assert_eq!(store.songs[0].versions.len(), HISTORY);
    }

    #[test]
    fn takes_pictures_only() {
        assert_eq!(picture_kind(b"\xFF\xD8\xFF\xE0"), Some("jpeg_pipe"));
        assert_eq!(picture_kind(b"#EXTM3U\n"), None);
    }
}
