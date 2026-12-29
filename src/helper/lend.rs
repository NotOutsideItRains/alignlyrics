//! Lending this PC: taking other people's AI work from the server while switched on.
//!
//! A job's audio and lyrics are kept here only while it runs. The server is told nothing about
//! this PC unless "show my hardware" is on, and then only what it is made of.
use super::*;
use crate::library::{INSTRUMENTAL, VOCALS};
use axum::extract::Json as Sent;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

const MOST_TASKS: usize = 8;
/// Gigabytes of memory one job needs, with each of the two vocal models.
const ROFORMER_GB: u64 = 6;
const DEMUCS_GB: u64 = 3;
/// Graphics memory to count for each job, where it can be read.
const VRAM_GB: u64 = 4;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Kept {
    /// Which of the account's computers this is, once it is set up.
    id: String,
    /// The key this computer asks for work with. It opens nothing else.
    token: String,
    /// What the benchmark found this PC does best with.
    best: Option<usize>,
    /// Seconds the benchmark's sample took on its own.
    seconds: Option<f64>,
}

#[derive(Default)]
pub(super) struct Lending {
    kept: Kept,
    /// Where `kept` is written. A bot's computer has a file of its own, beside a person's.
    file: &'static str,
    /// The switches, as the server last gave them.
    on: bool,
    /// Whether to tell others what this PC is made of.
    specs: bool,
    /// How many jobs at once; 0 picks for itself.
    tasks: usize,
    /// The server's ids of the jobs being done.
    holding: Vec<String>,
    /// How the benchmark is going, while it runs.
    measuring: Option<String>,
    note: Option<String>,
}

impl Lending {
    pub(super) fn read(folder: &Path) -> Lending {
        let file = if bot_key().is_some() { "lend-bot.json" } else { "lend.json" };
        let kept: Kept = std::fs::read_to_string(folder.join(file)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        // Whatever a job left behind if the helper was closed during it.
        let _ = std::fs::remove_dir_all(folder.join("lent"));
        Lending { kept, file, ..Lending::default() }
    }
}

impl Helper {
    fn lending(&self) -> MutexGuard<'_, Lending> {
        self.lending.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn keep_lending(&self) {
        let (kept, file) = {
            let lending = self.lending();
            (lending.kept.clone(), lending.file)
        };
        if let Err(e) = crate::library::write_secret(&self.folder.join(file), serde_json::to_vec_pretty(&kept).unwrap_or_default()) {
            crate::say!("Could not keep the lending settings: {e}");
        }
    }
}

/* ---------- Lending as a bot ---------- */

/// The key of the bot this PC is lent by, when the helper was started with one. It is read from
/// the environment so that it doesn't show in the list of running programs.
fn bot_key() -> Option<String> {
    std::env::var("ALIGNLYRICS_BOT_KEY").ok().map(|k| k.trim().to_string()).filter(|k| k.starts_with(crate::accounts::bots::KEY))
}

/// Makes this PC one of the bot's computers and switches its lending on. After that the bot's
/// switch is turned through the server's API, like any other.
fn set_up_bot(helper: &Helper, key: &str) -> Result<(), String> {
    let name = said("hostname", &[]).unwrap_or_default();
    let bearer = format!("Bearer {key}");
    let ask = |request: ureq::RequestBuilder<ureq::typestate::WithBody>, body: Value| -> Result<Value, String> {
        let request = request.header("authorization", &bearer).header("content-type", "application/json");
        let mut answer = request.send(body.to_string()).map_err(|e| format!("Could not reach the server: {e}"))?;
        let status = answer.status();
        let text = answer.body_mut().read_to_string().unwrap_or_default();
        match status.is_success() {
            true => Ok(serde_json::from_str(&text).unwrap_or_default()),
            false => Err(format!("The server refused ({}): {text}", status.as_u16())),
        }
    };
    let made = ask(helper.agent.post(format!("{}/api/computers", helper.server)), json!({ "name": name }))?;
    let (Some(id), Some(token)) = (made["id"].as_str(), made["token"].as_str()) else {
        return Err("The server's answer made no sense.".into());
    };
    {
        let mut l = helper.lending();
        (l.kept.id, l.kept.token) = (id.into(), token.into());
    }
    helper.keep_lending();
    ask(helper.agent.put(format!("{}/api/computers/{id}", helper.server)), json!({ "name": name, "on": true, "specs": false, "tasks": 0 }))?;
    crate::say!("This PC is now one of the bot's computers, and lending is on.");
    Ok(())
}

/* ---------- What this PC has ---------- */

fn said(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).output().ok().filter(|o| o.status.success())?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn powershell(script: &str) -> Option<String> {
    said("powershell", &["-NoProfile", "-NonInteractive", "-Command", script])
}

fn meminfo(key: &str) -> Option<u64> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    text.lines().find_map(|l| l.strip_prefix(key))?.split_whitespace().next()?.parse().ok()
}

fn free_gb() -> u64 {
    let kilobytes = match cfg!(windows) {
        true => powershell("(Get-CimInstance Win32_OperatingSystem).FreePhysicalMemory").and_then(|s| s.parse().ok()),
        false => meminfo("MemAvailable:"),
    };
    kilobytes.unwrap_or(0) >> 20
}

/// Free graphics memory, which only NVIDIA's own tool reports dependably.
fn free_vram_gb() -> Option<u64> {
    let text = said("nvidia-smi", &["--query-gpu=memory.free", "--format=csv,noheader,nounits"])?;
    text.lines().next()?.trim().parse::<u64>().ok().map(|megabytes| megabytes >> 10)
}

/// Graphics memory only counts when the models run there: what is free where it can be read,
/// or else what the card has in all.
fn card_memory_gb() -> Option<u64> {
    let card = crate::gpu::card()?;
    Some(free_vram_gb().unwrap_or(card.memory_gb))
}

/// The graphics cards worth naming, from one per line. Intel's built-in graphics are left out
/// beside another card.
fn real_cards(lines: &str) -> String {
    let all: Vec<&str> = lines.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let built_in = |card: &str| card.contains("Intel") && ["UHD", "HD Graphics", "Iris"].iter().any(|n| card.contains(n));
    let others: Vec<&str> = all.iter().copied().filter(|card| !built_in(card)).collect();
    if others.is_empty() { all } else { others }.join(", ")
}

/// Whether this PC has what a lyrics video takes: a browser to draw it and ffmpeg.
fn can_film() -> bool {
    // Fedora's own ffmpeg, for one, has no libx264.
    crate::exports::browser().is_some() && said("ffmpeg", &["-hide_banner", "-encoders"]).is_some_and(|all| all.contains("libx264"))
}

/// A lyrics video, from the song's files to the finished MP4.
fn film(helper: &Helper, cookie: &str, id: &str, file: &str, folder: &Path, far: &Mutex<Far>, gone: &AtomicBool, steps: &crate::log::Steps) -> Result<Vec<u8>, String> {
    let why = |(_, message): Failure| message;
    let say = |stage, done| *far.lock().unwrap_or_else(|e| e.into_inner()) = Far { stage, done, total: 100 };
    let at = format!("/api/work/{id}");
    let listed = helper.json(&format!("{at}/files"), cookie).map_err(why)?;
    let wanted: crate::exports::Wanted = serde_json::from_value(listed["wanted"].clone()).map_err(|e| e.to_string())?;
    // A plain file name, so nothing is written outside the job's folder.
    if Path::new(file).file_name().and_then(|n| n.to_str()) != Some(file) || file.contains(['/', '\\', ':']) || wanted.song != file {
        return Err("That isn't a song.".into());
    }
    let stem = Path::new(file).file_stem().and_then(|s| s.to_str()).ok_or("That isn't a song.")?;
    let library = folder.join("library");
    let song = library.join(stem).join(file);
    helper.save(&format!("{at}/audio"), cookie, &song, &|_| {}).map_err(why)?;
    for suffix in listed["files"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        if suffix.starts_with('.') && suffix.chars().all(|c| c.is_ascii_alphanumeric() || c == '.') {
            helper.save(&format!("{at}/files/{suffix}"), cookie, &beside(&song, suffix), &|_| {}).map_err(why)?;
        }
    }
    steps.at("drawing the video");
    say("drawing", 0);
    let tell = |encoding, percent: u8| {
        if encoding {
            steps.at("encoding the video");
        }
        say(if encoding { "encoding" } else { "drawing" }, usize::from(percent));
        !gone.load(Ordering::Relaxed)
    };
    crate::server::film_here(&library, &folder.join("settings"), wanted, &tell).map_err(|e| format!("{e:#}"))
}

/// Processor, graphics card, memory and system. Nothing that says whose PC it is.
fn specs() -> Value {
    let (cpu, gpu, memory, os) = if cfg!(windows) {
        let one = |script: &str| powershell(script).unwrap_or_default().lines().map(str::trim).collect::<Vec<_>>().join(", ");
        (
            one("(Get-CimInstance Win32_Processor).Name"),
            // Only cards on the PCI bus: screen-mirroring apps add pretend ones elsewhere.
            real_cards(&powershell("Get-CimInstance Win32_VideoController | Where-Object PNPDeviceID -like 'PCI*' | ForEach-Object Name").unwrap_or_default()),
            one("[math]::Round((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB)"),
            one("(Get-CimInstance Win32_OperatingSystem).Caption"),
        )
    } else {
        let line = |file: &str, key: &str| {
            let text = std::fs::read_to_string(file).unwrap_or_default();
            let found = text.lines().find_map(|l| l.strip_prefix(key));
            found.map(|v| v.trim_start_matches([' ', '\t', ':', '=']).trim_matches('"').to_string()).unwrap_or_default()
        };
        let gpu = real_cards(&said("sh", &["-c", "lspci | grep -E 'VGA|3D' | sed 's/.*: //'"]).unwrap_or_default());
        let memory = meminfo("MemTotal:").map(|kb| ((kb as f64 / 1_048_576.0).round() as u64).to_string()).unwrap_or_default();
        (line("/proc/cpuinfo", "model name"), gpu, memory, line("/etc/os-release", "PRETTY_NAME"))
    };
    let memory = if memory.is_empty() { memory } else { format!("{memory} GB") };
    json!({ "cpu": cpu, "gpu": gpu, "memory": memory, "os": os })
}

/// How many jobs Auto runs: what the benchmark found best, no more than memory has room for
/// now, and one until the benchmark has been run.
fn auto(best: Option<usize>, free: u64, vram: Option<u64>, need: u64) -> usize {
    let Some(best) = best else { return 1 };
    let room = (free / need) as usize;
    let graphics = vram.map_or(usize::MAX, |v| (v / VRAM_GB) as usize);
    best.min(room).min(graphics).clamp(1, MOST_TASKS)
}

fn need(models: &Path) -> u64 {
    match models.join("mel-roformer.fp16.onnx").is_file() {
        true => ROFORMER_GB,
        false => DEMUCS_GB,
    }
}

/* ---------- Doing the work ---------- */

struct Far {
    stage: &'static str,
    done: usize,
    total: usize,
}

/// One job, from fetching it to handing it in. `progress` is what the server is told.
fn work(helper: &Helper, cookie: &str, id: &str, file: &str, kind: &str, folder: &Path, far: &Mutex<Far>, gone: &AtomicBool) -> Result<(), String> {
    let why = |(_, message): Failure| message;
    let say = |stage, done, total| *far.lock().unwrap_or_else(|e| e.into_inner()) = Far { stage, done, total };
    say("downloading", 0, 0);
    let at = format!("/api/work/{id}");
    if kind == "video" {
        let steps = crate::log::Steps::new(format!("Video of \"{file}\" for someone"));
        crate::say!("{}: taken", steps.what());
        steps.at("downloading");
        say("drawing", 0, 0);
        let sent = film(helper, cookie, id, file, folder, far, gone, &steps)?;
        steps.at("sending the result");
        crate::say!("{}: sending {} KB", steps.what(), sent.len() >> 10);
        helper.post(&format!("{at}/done"), cookie, "video/mp4", sent).map_err(why)?;
        steps.end("done");
        return Ok(());
    }
    let models = helper.models(cookie).map_err(why)?;
    // The song's name only: nothing about who asked for it.
    let steps = crate::log::Steps::new(format!("{} of \"{file}\" for someone", if kind == "karaoke" { "Karaoke" } else { "Sync" }));
    crate::say!("{}: taken, running on {}", steps.what(), crate::gpu::name());
    steps.at("downloading");
    let extension = Path::new(file).extension().and_then(|e| e.to_str()).filter(|e| e.chars().all(|c| c.is_ascii_alphanumeric()));
    let song = folder.join(format!("song.{}", extension.unwrap_or("audio")));
    helper.save(&format!("{at}/audio"), cookie, &song, &|_| {}).map_err(why)?;
    steps.at("separating the vocals");
    say("separating", 0, 0);
    let sent = match kind {
        "karaoke" => {
            pipeline::separate_again(&song, &beside(&song, VOCALS), &models, &|done, all| {
                say("separating", done, all);
                !gone.load(Ordering::Relaxed)
            })
            .map_err(|e| format!("{e:#}"))?;
            flac_of(&beside(&song, INSTRUMENTAL), &folder.join("instrumental.flac"))?
        }
        _ => {
            let lyrics = beside(&song, ".lrc");
            helper.save(&format!("{at}/lyrics"), cookie, &lyrics, &|_| {}).map_err(why)?;
            // Vocals the server already has save separating the song again. Not having them is fine.
            if helper.save(&format!("{at}/vocals"), cookie, &beside(&song, VOCALS), &|_| {}).is_ok() {
                crate::say!("{}: the server has the vocals already", steps.what());
            }
            let sent_track = std::sync::Once::new();
            std::thread::scope(|scope| {
                let report = |progress: Progress| {
                    steps.follow(&progress);
                    // Once the song is separated its karaoke track goes back, while the words are still being timed.
                    if matches!(progress, Progress::FindingLines(..) | Progress::Aligning(..)) && beside(&song, INSTRUMENTAL).is_file() {
                        sent_track.call_once(|| {
                            scope.spawn(|| {
                                let sent = flac_of(&beside(&song, INSTRUMENTAL), &folder.join("instrumental.flac"))
                                    .and_then(|flac| helper.post(&format!("{at}/track"), cookie, "audio/flac", flac).map(|_| ()).map_err(why));
                                if let Err(e) = sent {
                                    crate::say!("{}: the karaoke track wasn't sent: {e}", steps.what());
                                }
                            });
                        });
                    }
                    match progress {
                        Progress::Separating(done, total) => say("separating", done, total),
                        Progress::FindingLines(done, total) => say("finding", done, total),
                        Progress::Aligning(done, total) => say("aligning", done, total),
                        Progress::Note(_) => {}
                    }
                };
                pipeline::run(&song, &lyrics, &models, &beside(&song, ENHANCED), false, &report).map(|_| ()).map_err(|e| format!("{e:#}"))
            })?;
            let out = beside(&song, ENHANCED);
            std::fs::read(out).map_err(|e| e.to_string())?
        }
    };
    steps.at("sending the result");
    crate::say!("{}: sending {} KB", steps.what(), sent.len() >> 10);
    helper.post(&format!("{at}/done"), cookie, "application/octet-stream", sent).map_err(why)?;
    steps.end("done");
    Ok(())
}

fn flac_of(track: &Path, flac: &Path) -> Result<Vec<u8>, String> {
    let made = Command::new("ffmpeg").args(["-v", "error", "-nostdin", "-y", "-i"]).arg(track).arg(flac).status();
    if !made.is_ok_and(|s| s.success()) {
        return Err("ffmpeg couldn't write the track.".into());
    }
    std::fs::read(flac).map_err(|e| e.to_string())
}

/// Runs a job, telling the server now and then that it is still going.
fn take(helper: Arc<Helper>, cookie: String, id: String, file: String, kind: String) {
    let folder = helper.folder.join("lent").join(&id);
    let name = file.clone();
    let far = Arc::new(Mutex::new(Far { stage: "downloading", done: 0, total: 0 }));
    let (gone, over) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let beat = {
        let (helper, cookie, id, far, gone, over) = (helper.clone(), cookie.clone(), id.clone(), far.clone(), gone.clone(), over.clone());
        std::thread::spawn(move || {
            while !over.load(Ordering::Relaxed) {
                let body = {
                    let far = far.lock().unwrap_or_else(|e| e.into_inner());
                    json!({ "stage": far.stage, "done": far.done, "total": far.total }).to_string()
                };
                let told = helper.post(&format!("/api/work/{id}/progress"), &cookie, "application/json", body.into_bytes());
                // Taken back, or lending was switched off.
                if told.is_err_and(|(status, _)| status == StatusCode::GONE) || !helper.lending().on {
                    gone.store(true, Ordering::Relaxed);
                }
                std::thread::sleep(Duration::from_secs(2));
            }
        })
    };
    let run = || {
        std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        work(&helper, &cookie, &id, &file, &kind, &folder, &far, &gone)
    };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).unwrap_or_else(|_| Err("It crashed.".into()));
    over.store(true, Ordering::Relaxed);
    let _ = beat.join();
    // Nobody else's song stays here.
    let _ = std::fs::remove_dir_all(&folder);
    match result {
        Ok(()) => {}
        Err(e) if !gone.load(Ordering::Relaxed) => {
            crate::say!("The job for \"{name}\" failed: {e}");
            let body = json!({ "error": "The lent PC couldn't do it." }).to_string();
            let _ = helper.post(&format!("/api/work/{id}/fail"), &cookie, "application/json", body.into_bytes());
        }
        Err(_) => crate::say!("The job for \"{name}\" was stopped: taken back, or lending was switched off."),
    }
    helper.lending().holding.retain(|h| *h != id);
}

/// Asks the server for work for as long as lending is on.
pub(super) fn start(helper: Arc<Helper>) {
    std::thread::spawn(move || {
        let mut told: Option<Value> = None;
        // Whether the window has yet said if this PC is lending.
        let mut unsaid = true;
        let bot = bot_key();
        if bot.is_none() && helper.lending().kept.token.is_empty() {
            crate::say!("This PC is not lending. To lend it, open the account page here and press \"Set up this PC\".");
        }
        let video = can_film();
        if !video {
            crate::say!("This PC won't be given lyrics videos: that takes Chrome, Chromium or Edge, and ffmpeg with libx264.");
        }
        let mut refused = String::new();
        loop {
            if let Some(key) = bot.as_deref().filter(|_| helper.lending().kept.token.is_empty()) {
                if let Err(why) = set_up_bot(&helper, key) {
                    if why != refused {
                        crate::say!("Lending: {why}");
                        refused = why;
                    }
                    std::thread::sleep(Duration::from_secs(30));
                    continue;
                }
            }
            let (kept, holding, measuring, on, shown, tasks) = {
                let l = helper.lending();
                (l.kept.clone(), l.holding.clone(), l.measuring.is_some(), l.on, l.specs, l.tasks)
            };
            let mut took = false;
            if !kept.token.is_empty() && !measuring {
                // This PC's own sync comes first.
                let own = helper.job().as_ref().is_some_and(|j| j.ended.is_none());
                let slots = match (on && !own, tasks) {
                    (false, _) => 0,
                    (true, 0) if kept.best.is_some() => auto(kept.best, free_gb(), card_memory_gb(), need(&helper.folder.join("models"))),
                    (true, 0) => 1,
                    (true, n) => n.min(MOST_TASKS),
                };
                // While jobs run, Auto doesn't cut its own room because they are using memory.
                let slots = if tasks == 0 && on && !own { slots.max(holding.len()) } else { slots };
                let specs = shown.then(|| told.get_or_insert_with(specs).clone());
                let body = json!({ "slots": slots, "holding": holding, "specs": specs, "video": video, "seconds": kept.seconds }).to_string();
                let cookie = device(&kept.token);
                let note = match helper.post("/api/work/next", &cookie, "application/json", body.into_bytes()) {
                    Ok((_, body)) => {
                        let answer: Value = serde_json::from_slice(&body).unwrap_or_default();
                        let now = answer["on"].as_bool().unwrap_or(false);
                        if now != on || std::mem::take(&mut unsaid) {
                            crate::say!("Lending this PC is {}.", if now { "on" } else { "off" });
                        }
                        {
                            let mut l = helper.lending();
                            (l.on, l.specs) = (now, answer["specs"].as_bool().unwrap_or(false));
                            l.tasks = answer["tasks"].as_u64().unwrap_or(0) as usize;
                        }
                        let job = &answer["job"];
                        let text = |key: &str| job[key].as_str().unwrap_or_default().to_string();
                        let id = text("id");
                        if !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric()) {
                            helper.lending().holding.push(id.clone());
                            let (helper, file, kind) = (helper.clone(), text("file"), text("kind"));
                            std::thread::spawn(move || take(helper, cookie, id, file, kind));
                            took = true;
                        }
                        None
                    }
                    Err((StatusCode::UNAUTHORIZED, _)) => {
                        {
                            let mut l = helper.lending();
                            l.on = false;
                            (l.kept.id, l.kept.token) = (String::new(), String::new());
                        }
                        helper.keep_lending();
                        crate::say!("This PC was removed from the account. Set it up again to lend it.");
                        None
                    }
                    Err((_, e)) => Some(e),
                };
                if note != helper.lending().note {
                    if let Some(note) = &note {
                        crate::say!("Lending: {note}");
                    }
                }
                helper.lending().note = note;
            }
            std::thread::sleep(Duration::from_secs(if took { 1 } else { 4 }));
        }
    });
}

/// How a set-up computer signs its requests.
fn device(token: &str) -> String {
    format!("{}={token}", crate::accounts::computers::DEVICE)
}

/* ---------- The benchmark ---------- */

/// Eight seconds of tones and noise: something to separate that is nobody's song.
fn sample(path: &Path) -> Result<()> {
    let spec = hound::WavSpec { channels: 2, sample_rate: 44_100, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut writer = hound::WavWriter::create(path, spec)?;
    let mut noise = 1u32;
    for i in 0..8 * 44_100 {
        noise ^= noise << 13;
        noise ^= noise >> 17;
        noise ^= noise << 5;
        let t = i as f32 / 44_100.0;
        let tone = (t * 220.0 * std::f32::consts::TAU).sin() * 0.3 + (t * 330.0 * std::f32::consts::TAU).sin() * 0.2;
        let value = ((tone + (noise as f32 / u32::MAX as f32 - 0.5) * 0.1) * 32767.0) as i16;
        writer.write_sample(value)?;
        writer.write_sample(value)?;
    }
    Ok(writer.finalize()?)
}

/// Seconds that `jobs` copies of the sample take side by side.
fn timed_run(models: &Path, folder: &Path, jobs: usize) -> Result<f64> {
    let songs: Vec<PathBuf> = (0..jobs).map(|i| folder.join(format!("sample{i}.wav"))).collect();
    for song in &songs {
        sample(song)?;
    }
    let started = Instant::now();
    std::thread::scope(|scope| {
        let running: Vec<_> = songs.iter().map(|song| scope.spawn(move || pipeline::separate_again(song, &beside(song, VOCALS), models, &|_, _| true))).collect();
        running.into_iter().try_for_each(|r| r.join().map_err(|_| anyhow::anyhow!("It crashed."))?.map(|_| ()))
    })?;
    Ok(started.elapsed().as_secs_f64())
}

/// Tries one job, then more side by side, for as long as that gets more done and fits in memory.
fn measure(helper: &Helper, cookie: &str) -> Result<(usize, f64), String> {
    let models = helper.models(cookie).map_err(|(_, m)| m)?;
    let folder = helper.folder.join("benchmark");
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let need = need(&models);
    let mut found = (1, 0.0);
    let mut fastest = 0.0;
    for jobs in 1..=4 {
        if jobs > 1 && free_gb() < need * jobs as u64 {
            break;
        }
        helper.lending().measuring = Some(format!("Trying {jobs} at once"));
        let gave_up = crate::gpu::gave_up();
        let seconds = timed_run(&models, &folder, jobs).map_err(|e| format!("{e:#}"));
        let seconds = match seconds {
            Ok(seconds) => seconds,
            // One too many is an answer too.
            Err(_) if jobs > 1 => break,
            Err(e) => return Err(e),
        };
        // The card couldn't take this many, so the time says nothing about it.
        if jobs > 1 && crate::gpu::gave_up() > gave_up {
            break;
        }
        let rate = jobs as f64 / seconds.max(0.001);
        if jobs == 1 {
            found.1 = seconds;
        } else if rate < fastest * 1.2 {
            break;
        }
        (found.0, fastest) = (jobs, rate);
    }
    let _ = std::fs::remove_dir_all(folder);
    Ok(found)
}

async fn benchmark(State(helper): State<Arc<Helper>>, headers: HeaderMap) -> Result<StatusCode, Failure> {
    let signed = cookie(&headers);
    let (asked, cookie) = (helper.clone(), signed.clone());
    blocking(move || asked.account(&cookie).map(|_| ())).await?;
    {
        let own = helper.job().as_ref().is_some_and(|j| j.ended.is_none());
        let mut lending = helper.lending();
        if own || !lending.holding.is_empty() || lending.measuring.is_some() {
            return Err(fail(StatusCode::CONFLICT, "This PC is busy. Try again when it has finished."));
        }
        (lending.measuring, lending.note) = (Some("Getting ready".into()), None);
    }
    std::thread::spawn(move || {
        let run = || measure(&helper, &signed);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).unwrap_or_else(|_| Err("It crashed.".into()));
        {
            let mut lending = helper.lending();
            lending.measuring = None;
            match result {
                Ok((best, seconds)) => (lending.kept.best, lending.kept.seconds) = (Some(best), Some(seconds)),
                Err(e) => lending.note = Some(format!("The benchmark didn't finish: {e}")),
            }
        }
        helper.keep_lending();
    });
    Ok(StatusCode::ACCEPTED)
}

/* ---------- The switch ---------- */

fn state(helper: &Helper) -> Value {
    let (kept, working, measuring, note) = {
        let l = helper.lending();
        (l.kept.clone(), l.holding.len(), l.measuring.clone(), l.note.clone())
    };
    let auto = kept.best.map_or(1, |_| auto(kept.best, free_gb(), card_memory_gb(), need(&helper.folder.join("models"))));
    let id = (!kept.id.is_empty()).then_some(kept.id);
    json!({ "id": id, "auto": auto, "working": working, "measuring": measuring, "note": note })
}

async fn show(State(helper): State<Arc<Helper>>, headers: HeaderMap) -> Result<Sent<Value>, Failure> {
    blocking(move || {
        helper.account(&cookie(&headers))?;
        Ok(Sent(state(&helper)))
    })
    .await
}

#[derive(Deserialize)]
struct Named {
    name: String,
}

/// Makes this PC one of the signed-in account's computers. Its lending switch starts off.
async fn set_up(State(helper): State<Arc<Helper>>, headers: HeaderMap, Sent(wanted): Sent<Named>) -> Result<Sent<Value>, Failure> {
    blocking(move || {
        let body = json!({ "name": wanted.name }).to_string();
        let (_, said) = helper.post("/api/computers", &cookie(&headers), "application/json", body.into_bytes())?;
        let made: Value = serde_json::from_slice(&said).map_err(|e| fail(StatusCode::BAD_GATEWAY, e))?;
        let (Some(id), Some(token)) = (made["id"].as_str(), made["token"].as_str()) else {
            return Err(fail(StatusCode::BAD_GATEWAY, "The server's answer made no sense."));
        };
        {
            let mut l = helper.lending();
            (l.kept.id, l.kept.token) = (id.into(), token.into());
            (l.on, l.specs, l.tasks, l.note) = (false, false, 0, None);
        }
        helper.keep_lending();
        crate::say!("This PC was set up for lending. Its switch is on the account page.");
        Ok(Sent(state(&helper)))
    })
    .await
}

pub(super) fn routes() -> Router<Arc<Helper>> {
    Router::new().route("/api/helper/lend", get(show)).route("/api/helper/lend/setup", post(set_up)).route("/api/helper/benchmark", post(benchmark))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_real_card() {
        assert_eq!(real_cards("Intel(R) UHD Graphics 630\r\nNVIDIA GeForce GTX 1050 Ti\r\n"), "NVIDIA GeForce GTX 1050 Ti");
        assert_eq!(real_cards("Intel(R) UHD Graphics 630"), "Intel(R) UHD Graphics 630");
        assert_eq!(real_cards(""), "");
    }

    #[test]
    fn auto_stays_within_the_memory() {
        assert_eq!(auto(None, 64, None, 6), 1);
        assert_eq!(auto(Some(3), 64, None, 6), 3);
        assert_eq!(auto(Some(3), 13, None, 6), 2);
        assert_eq!(auto(Some(3), 64, Some(5), 6), 1);
        assert_eq!(auto(Some(3), 1, Some(0), 6), 1);
    }
}
