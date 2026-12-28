//! Which processor the models run on: a graphics card where there is a usable one (through DirectML
//! on Windows, WebGPU over Vulkan on Linux), and the computer's processor otherwise or when the card
//! can't do a job.
use anyhow::Result;
use ort::session::Session;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

#[derive(Clone)]
pub struct Card {
    /// Where the system lists it, which is how DirectML is told which to use.
    pub index: i32,
    pub name: String,
    /// The card's own memory.
    pub memory_gb: u64,
}

/// A card with less memory of its own than this is left alone, as built-in graphics are.
#[cfg(windows)]
const LEAST_GB: u64 = 2;
/// A file of this name where the program is started keeps the models on the processor.
const OFF_FILE: &str = "no-gpu.txt";

static OFF: AtomicBool = AtomicBool::new(false);
static GAVE_UP: AtomicUsize = AtomicUsize::new(0);

/// The one with the most memory of its own, so built-in graphics listed first is not taken.
#[cfg(windows)]
fn find() -> Option<Card> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE};
    // SAFETY: plain calls on a factory made here; nothing outlives it.
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.ok()?;
    (0..)
        .map_while(|index| unsafe { factory.EnumAdapters1(index) }.ok().map(|adapter| (index, adapter)))
        .filter_map(|(index, adapter)| {
            let about = unsafe { adapter.GetDesc1() }.ok()?;
            let name = String::from_utf16_lossy(&about.Description).trim_end_matches('\0').trim().to_string();
            // Rounded, as a 4 GB card reports a little less.
            let memory_gb = (about.DedicatedVideoMemory as u64 + (1 << 29)) >> 30;
            let software = about.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0;
            (!software && memory_gb >= LEAST_GB).then_some(Card { index: index as i32, name, memory_gb })
        })
        .max_by_key(|card| card.memory_gb)
}

/// The first AMD or NVIDIA card the system can render with. Intel's graphics are mostly built in and
/// no faster than the processor, so they are left alone.
#[cfg(target_os = "linux")]
fn find() -> Option<Card> {
    if !vulkan() {
        crate::say!("No Vulkan here, so the models run on the processor. Install Vulkan and its driver (mesa-vulkan-drivers) to use the graphics card.");
        return None;
    }
    cards(Path::new("/sys/class/drm"), Path::new("/dev/dri"))
}

#[cfg(target_os = "linux")]
fn vulkan() -> bool {
    ["/usr/lib", "/usr/lib64", "/lib", "/lib64", "/usr/lib/x86_64-linux-gnu", "/usr/local/lib"]
        .iter()
        .any(|folder| Path::new(folder).join("libvulkan.so.1").exists())
}

#[cfg(target_os = "linux")]
fn cards(listed: &Path, devices: &Path) -> Option<Card> {
    let read = |path: PathBuf| std::fs::read_to_string(path).ok().map(|s| s.trim().to_string());
    let mut found: Vec<Card> = std::fs::read_dir(listed)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let index: i32 = name.strip_prefix("card")?.parse().ok()?;
            let device = entry.path().join("device");
            let maker = match read(device.join("vendor"))?.as_str() {
                "0x1002" => "AMD graphics",
                "0x10de" => "NVIDIA graphics",
                _ => return None,
            };
            // A card the program may not open, as in a container without it, is no use.
            let node = std::fs::read_dir(device.join("drm")).ok()?.flatten().map(|e| e.file_name()).find(|n| n.to_string_lossy().starts_with("renderD"))?;
            std::fs::OpenOptions::new().read(true).write(true).open(devices.join(node)).ok()?;
            // The card's own memory, where the driver says; built-in graphics have little.
            let memory_gb = read(device.join("mem_info_vram_total")).and_then(|b| b.parse::<u64>().ok()).map_or(4, |b| (b + (1 << 29)) >> 30);
            Some(Card { index, name: maker.into(), memory_gb })
        })
        .collect();
    found.sort_by_key(|card| (card.memory_gb, -card.index));
    found.pop()
}

#[cfg(not(any(windows, target_os = "linux")))]
fn find() -> Option<Card> {
    None
}

/// One run at a time on a card under WebGPU, which shares one device between sessions.
#[cfg(target_os = "linux")]
fn turn() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

/// The card jobs go to, if any.
pub fn card() -> Option<Card> {
    static FOUND: OnceLock<Option<Card>> = OnceLock::new();
    if OFF.load(Ordering::Relaxed) || std::env::var_os("ALIGNLYRICS_CPU").is_some() || Path::new(OFF_FILE).exists() {
        return None;
    }
    FOUND.get_or_init(find).clone()
}

/// Keeps every job on the processor, or lets the card take them again. For comparing the two.
pub fn set_off(off: bool) {
    OFF.store(off, Ordering::Relaxed);
}

/// What the models run on, to say in a log.
pub fn name() -> String {
    card().map_or_else(|| "the processor".into(), |c| format!("{} ({} GB)", c.name, c.memory_gb))
}

/// How many jobs the card couldn't do since the start.
pub fn gave_up() -> usize {
    GAVE_UP.load(Ordering::Relaxed)
}

/// Jobs in a row the card couldn't do, by model. After a few the model stays on the processor
/// until the program restarts.
static STRIKES: Mutex<BTreeMap<PathBuf, u32>> = Mutex::new(BTreeMap::new());
const MOST_STRIKES: u32 = 3;
/// Times a job goes back to the card after Windows reset it.
const RETRIES: u32 = 2;

fn strikes() -> MutexGuard<'static, BTreeMap<PathBuf, u32>> {
    STRIKES.lock().unwrap_or_else(|e| e.into_inner())
}

/// The card `model` should be tried on.
fn usable(model: &Path) -> Option<Card> {
    let card = card().filter(|_| strikes().get(model).is_none_or(|&n| n < MOST_STRIKES))?;
    crate::say!("Running {} on {}", file_of(model), card.name);
    Some(card)
}

fn file_of(model: &Path) -> String {
    model.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// What to do after `error` on the card: whether to try the card again. Errors that aren't the
/// model's, like being stopped or lyrics that don't fit, are given back.
fn after(model: &Path, card: &Card, error: anyhow::Error, retries: &mut u32) -> Result<bool> {
    if !error.chain().any(|cause| cause.is::<ort::Error>()) {
        return Err(error);
    }
    let file = file_of(model);
    // Windows resets a card that is busy too long with one thing, often because something else
    // is using it too. It usually works again a moment later.
    let said = format!("{error:#}");
    let reset = ["887A0005", "887A0006", "887A0007", "887A0020"].iter().any(|code| said.contains(code));
    if reset && *retries > 0 {
        *retries -= 1;
        crate::say!("{file}: {} stopped answering. Trying it again in a moment.", card.name);
        std::thread::sleep(Duration::from_secs(5));
        return Ok(true);
    }
    crate::say!("{file} failed on {}: {said}. Doing it on the processor instead.", card.name);
    GAVE_UP.fetch_add(1, Ordering::Relaxed);
    *strikes().entry(model.to_path_buf()).or_default() += 1;
    Ok(false)
}

/// A model run piece by piece, so a card that fails part way loses only the piece it was on.
pub struct Model<'a> {
    file: &'a Path,
    card: Option<Card>,
    session: Option<Session>,
    retries: u32,
}

impl<'a> Model<'a> {
    pub fn new(file: &'a Path) -> Model<'a> {
        Model { file, card: usable(file), session: None, retries: RETRIES }
    }

    pub fn run<T>(&mut self, mut work: impl FnMut(&mut Session) -> Result<T>) -> Result<T> {
        loop {
            #[cfg(target_os = "linux")]
            let _turn = self.card.is_some().then(turn);
            let done = match &mut self.session {
                Some(session) => work(session),
                None => crate::align::open_on(self.file, self.card.as_ref()).and_then(|session| work(self.session.insert(session))),
            };
            match (done, &self.card) {
                (Err(error), Some(card)) => {
                    // Lets go of the card before asking anything of it again.
                    self.session = None;
                    if !after(self.file, card, error, &mut self.retries)? {
                        self.card = None;
                    }
                }
                (done, _) => return done,
            }
        }
    }
}

impl Drop for Model<'_> {
    fn drop(&mut self) {
        if self.card.is_some() && self.session.is_some() {
            strikes().remove(self.file);
        }
    }
}

/// Does all of `work` with `model` on the card, and again where `Model` would.
pub fn with<T>(model: &Path, mut work: impl FnMut(Option<&Card>) -> Result<T>) -> Result<T> {
    let Some(card) = usable(model) else { return work(None) };
    let mut retries = RETRIES;
    loop {
        #[cfg(target_os = "linux")]
        let waiting = turn();
        let done = work(Some(&card));
        #[cfg(target_os = "linux")]
        drop(waiting);
        match done {
            Ok(done) => {
                strikes().remove(model);
                return Ok(done);
            }
            Err(error) => {
                if !after(model, &card, error, &mut retries)? {
                    return work(None);
                }
            }
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::cards;

    #[test]
    fn takes_the_card_with_memory_and_leaves_intel() {
        let at = std::env::temp_dir().join(format!("alignlyrics-gpu-{}", std::process::id()));
        std::fs::create_dir_all(at.join("dev")).unwrap();
        for (card, vendor, memory, node) in [("card0", "0x8086", "0", "renderD128"), ("card1", "0x1002", "1073741824", "renderD129"), ("card2", "0x10de", "4294967296", "renderD130")] {
            let device = at.join("drm").join(card).join("device");
            std::fs::create_dir_all(device.join("drm").join(node)).unwrap();
            std::fs::write(device.join("vendor"), vendor).unwrap();
            std::fs::write(device.join("mem_info_vram_total"), memory).unwrap();
            std::fs::write(at.join("dev").join(node), "").unwrap();
        }
        let found = cards(&at.join("drm"), &at.join("dev")).unwrap();
        assert_eq!((found.index, found.memory_gb), (2, 4));
        std::fs::remove_file(at.join("dev").join("renderD130")).unwrap();
        assert_eq!(cards(&at.join("drm"), &at.join("dev")).unwrap().index, 1);
        let _ = std::fs::remove_dir_all(at);
    }
}
