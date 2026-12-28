use alignlyrics::pipeline::{self, Progress};
use alignlyrics::{helper, server};
use anyhow::{bail, Context, Result};
use std::path::PathBuf;
use std::time::Instant;

const USAGE: &str = "Usage:
  alignlyrics serve [--folder <songs>] [--models <folder>] [--port <number>] [--open] [--lan] [--lan-port <number>]
      Runs the web app on this computer. Songs and lyrics are kept in the songs folder
      (\"library\" by default), each song in a folder of its own. Without --folder, songs lying
      loose in the current folder are moved there.
      --lan opens the app to your network, so a phone can use it, and also shares lyrics,
      read-only and with a key, on port 8318.
  alignlyrics helper [--server <address>] [--port <number>]
      For a Member's own PC: shows the server's app, and can sync songs on this PC instead.
      A copy of this program named alignlyrics-helper does this when just opened.
  alignlyrics server-ai <on|off>
      Whether this computer separates vocals and times lyrics itself. Close the app first.
  alignlyrics pack-helper [<file.zip>]
      Writes the helper for this kind of computer, for a server on another kind to hand to Members.
  alignlyrics password <username>
      Sets a new password for an account whose password was forgotten. Close the app first.
  alignlyrics compare-gpu [<song> <lyrics>] [--models <folder>]
      Times one song on the processor and on the graphics card (Windows), and compares them.
  alignlyrics <song> <lyrics> [--models <folder>] [--out <file.lrc>] [--ignore-times]
      Times every word of one song's English lyrics: a line-synced .lrc, or plain text.
      --ignore-times finds the lines from the audio even when the file has them.";

#[derive(Default)]
struct Args {
    files: Vec<PathBuf>,
    models: Option<PathBuf>,
    out: Option<PathBuf>,
    folder: Option<PathBuf>,
    port: Option<u16>,
    open: bool,
    lan: bool,
    lan_port: Option<u16>,
    ignore_times: bool,
    server: Option<String>,
}

fn args() -> Result<Args> {
    let mut args = Args::default();
    let mut it = std::env::args_os().skip(1);
    while let Some(arg) = it.next() {
        let mut value = || it.next().map(PathBuf::from).context(USAGE);
        match arg.to_str() {
            Some("--models") => args.models = Some(value()?),
            Some("--out") => args.out = Some(value()?),
            Some("--folder") => args.folder = Some(value()?),
            Some("--port") => args.port = Some(value()?.to_str().and_then(|p| p.parse().ok()).context(USAGE)?),
            Some("--open") => args.open = true,
            Some("--lan") => args.lan = true,
            Some("--lan-port") => {
                args.lan_port = Some(value()?.to_str().and_then(|p| p.parse().ok()).context(USAGE)?);
                args.lan = true;
            }
            Some("--ignore-times") => args.ignore_times = true,
            Some("--server") => args.server = Some(value()?.to_str().context(USAGE)?.to_string()),
            Some(flag) if flag.starts_with("--") => bail!(USAGE),
            _ => args.files.push(PathBuf::from(arg)),
        }
    }
    Ok(args)
}

fn align(song: PathBuf, lyrics: PathBuf, models: PathBuf, out: Option<PathBuf>, ignore_times: bool) -> Result<()> {
    let out = out.unwrap_or_else(|| lyrics.with_extension("enhanced.lrc"));
    if out == lyrics || out == song {
        bail!("The output would overwrite an input file.");
    }
    let started = Instant::now();
    let summary = pipeline::run(&song, &lyrics, &models, &out, ignore_times, &|progress| match progress {
        Progress::Separating(done, all) => println!("Separating the vocals: {done}/{all}"),
        Progress::FindingLines(done, all) => println!("Finding the lines: {done}/{all}"),
        Progress::Aligning(0, all) => println!("Aligning {all} lines"),
        Progress::Aligning(..) => {}
        Progress::Note(note) => println!("  {note}"),
    })?;
    println!(
        "Aligned {} of {} lines in {:.0} s. Wrote {}",
        summary.aligned,
        summary.lines,
        started.elapsed().as_secs_f64(),
        out.display()
    );
    Ok(())
}

fn main() -> Result<()> {
    let mut args = args()?;
    let program = std::env::current_exe().ok().and_then(|p| Some(p.file_stem()?.to_string_lossy().to_lowercase()));
    let opened = args.files.is_empty() && program.is_some_and(|name| name.starts_with("alignlyrics-helper"));
    if opened || matches!(&args.files[..], [command] if command.as_os_str() == "helper") {
        let done = helper::run(args.server.take(), args.port.unwrap_or(helper::PORT), opened || args.open);
        // Opened by a double click, the window would close before the reason could be read.
        if let (true, Err(e)) = (opened, &done) {
            println!("{e:#}\nPress Enter to close.");
            let _ = std::io::stdin().read_line(&mut String::new());
        }
        return done;
    }
    if let [command, username] = &args.files[..] {
        if command.as_os_str() == "password" {
            println!("New password for {} (it shows as you type):", username.display());
            let mut password = String::new();
            std::io::stdin().read_line(&mut password)?;
            server::reset_password(&username.to_string_lossy(), password.trim_end_matches(['\r', '\n']))?;
            println!("Changed.");
            return Ok(());
        }
    }
    match &args.files[..] {
        [command, choice] if command.as_os_str() == "server-ai" => {
            let on = match choice.to_str() {
                Some("on") => true,
                Some("off") => false,
                _ => bail!(USAGE),
            };
            server::set_server_ai(on)?;
            println!("AI work on this computer is {}.", if on { "on" } else { "off" });
            return Ok(());
        }
        [command, rest @ ..] if command.as_os_str() == "pack-helper" && rest.len() <= 1 => {
            let system = std::env::consts::OS;
            let out = rest.first().cloned().unwrap_or_else(|| format!("alignlyrics-helper-{system}.zip").into());
            server::pack_helper(&out)?;
            println!("Wrote {}", out.display());
            return Ok(());
        }
        _ => {}
    }
    let models = args.models.take().or_else(pipeline::default_models).context("Pass --models with the models folder.")?;
    match &args.files[..] {
        [command] if command.as_os_str() == "compare-gpu" => alignlyrics::compare::run(None, &models),
        [command, song, lyrics] if command.as_os_str() == "compare-gpu" => {
            alignlyrics::compare::run(Some((song.clone(), lyrics.clone())), &models)
        }
        [command] if command.as_os_str() == "serve" => {
            let (folder, loose) = match args.folder {
                Some(folder) => (folder, None),
                None => (PathBuf::from("library"), Some(PathBuf::from("."))),
            };
            let lan = args.lan.then(|| args.lan_port.unwrap_or(8318));
            server::run(folder, loose, models, args.port.unwrap_or(8317), args.open, lan)
        }
        [song, lyrics] => align(song.clone(), lyrics.clone(), models, args.out, args.ignore_times),
        _ => bail!(USAGE),
    }
}
