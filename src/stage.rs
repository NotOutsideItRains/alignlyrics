//! Films a video whose lyrics are drawn by braccato or am-lyrics. The page in the hidden browser
//! holds the frame at full size; its clock is moved on one frame at a time over the DevTools
//! protocol and a picture is taken of each, so no frame is dropped however slow the computer is.
use anyhow::{anyhow, bail, ensure, Context, Result};
use base64::Engine;
use serde_json::{json, Value};
use std::net::TcpStream;
use std::path::Path;
use std::time::{Duration, Instant};
use tungstenite::{Message, WebSocket};

const FPS: usize = 30;

struct Browser {
    socket: WebSocket<TcpStream>,
    session: Option<String>,
    last: u64,
    /// The last frame's worth of time has passed.
    stepped: bool,
}

impl Browser {
    fn connect(profile: &Path) -> Result<Self> {
        let file = profile.join("DevToolsActivePort");
        let asked = Instant::now();
        let (port, path) = loop {
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            if let Some((port, path)) = text.split_once('\n') {
                if let Ok(port) = port.trim().parse::<u16>() {
                    break (port, path.trim().to_string());
                }
            }
            ensure!(asked.elapsed() < Duration::from_secs(40), "The browser that films the video did not start.");
            std::thread::sleep(Duration::from_millis(200));
        };
        let stream = TcpStream::connect(("127.0.0.1", port))?;
        stream.set_read_timeout(Some(Duration::from_secs(90)))?;
        let (socket, _) = tungstenite::client(format!("ws://127.0.0.1:{port}{path}"), stream)
            .map_err(|e| anyhow!("Could not talk to the browser: {e}"))?;
        let mut browser = Browser { socket, session: None, last: 0, stepped: false };
        let target = browser.call("Target.createTarget", json!({ "url": "about:blank" }))?;
        let attached = browser.call("Target.attachToTarget", json!({ "targetId": target["targetId"], "flatten": true }))?;
        browser.session = attached["sessionId"].as_str().map(String::from);
        Ok(browser)
    }

    fn read(&mut self) -> Result<Value> {
        loop {
            let message = self.socket.read().context("The browser filming the video stopped answering.")?;
            let Message::Text(text) = message else { continue };
            let value: Value = serde_json::from_str(&text)?;
            if value["method"] == "Emulation.virtualTimeBudgetExpired" {
                self.stepped = true;
            }
            return Ok(value);
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.last += 1;
        let mut message = json!({ "id": self.last, "method": method, "params": params });
        if let Some(session) = &self.session {
            message["sessionId"] = json!(session);
        }
        self.socket.send(Message::text(message.to_string()))?;
        loop {
            let mut answer = self.read()?;
            if answer["id"] == self.last {
                ensure!(answer["error"].is_null(), "The browser refused {method}: {}", answer["error"]["message"]);
                return Ok(answer["result"].take());
            }
        }
    }

    fn run(&mut self, script: String) -> Result<Value> {
        let mut result = self.call("Runtime.evaluate", json!({ "expression": script, "returnByValue": true }))?;
        ensure!(result["exceptionDetails"].is_null(), "The video page failed: {}", result["exceptionDetails"]["exception"]["description"]);
        Ok(result["result"]["value"].take())
    }

    /// Lets the page live for this many milliseconds, then stops its clock again.
    fn advance(&mut self, milliseconds: f64) -> Result<()> {
        self.stepped = false;
        self.call("Emulation.setVirtualTimePolicy", json!({ "policy": "advance", "budget": milliseconds }))?;
        while !self.stepped {
            self.read()?;
        }
        Ok(())
    }
}

/// Films the page at `url`, in the form `clip::render` takes. `progress` gets a percentage and
/// says whether to carry on; nothing comes back if it said no.
pub fn film(profile: &Path, url: &str, size: (u32, u32), mut progress: impl FnMut(u8) -> bool) -> Result<Option<Vec<u8>>> {
    let mut browser = Browser::connect(profile)?;
    let (width, height) = size;
    browser.call("Emulation.setDeviceMetricsOverride", json!({ "width": width, "height": height, "deviceScaleFactor": 1, "mobile": false }))?;
    browser.call("Emulation.setDefaultBackgroundColorOverride", json!({ "color": { "r": 0, "g": 0, "b": 0, "a": 0 } }))?;
    browser.call("Page.navigate", json!({ "url": url }))?;
    let asked = Instant::now();
    let mut head = loop {
        let found = browser.run("window.alignStage ? window.alignStage.head : null".into())?;
        if !found.is_null() {
            break found;
        }
        // The page reports its own trouble; this only notices that it did.
        if !progress(0) {
            return Ok(None);
        }
        ensure!(asked.elapsed() < Duration::from_secs(90), "The video page did not get ready.");
        std::thread::sleep(Duration::from_millis(250));
    };
    let total = head["total"].as_u64().unwrap_or(0) as usize;
    ensure!(total > 0 && total <= 95 * FPS, "That video is too long, or empty.");
    // Pictures with a moving cover under them have to stay see-through.
    let shot = if head["motion"].is_null() {
        json!({ "format": "jpeg", "quality": 92, "optimizeForSpeed": true })
    } else {
        json!({ "format": "png", "optimizeForSpeed": true })
    };
    let step = 1000.0 / FPS as f64;
    browser.call("Emulation.setVirtualTimePolicy", json!({ "policy": "pause" }))?;
    // A second of run-up, for the lines to find their places. The song has to move during it too,
    // or the word animations run ahead of it.
    for n in -(FPS as i64)..0 {
        browser.run(format!("window.alignStage.at({n})"))?;
        browser.advance(step)?;
        browser.run("window.alignStage.sync()".into())?;
        browser.call("Page.captureScreenshot", json!({ "format": "jpeg", "quality": 10, "optimizeForSpeed": true }))?;
    }
    let mut images: Vec<u8> = Vec::new();
    let mut frames: Vec<(usize, usize)> = Vec::new();
    let mut previous = String::new();
    for n in 0..total {
        browser.run(format!("window.alignStage.at({n})"))?;
        browser.advance(step)?;
        browser.run("window.alignStage.sync()".into())?;
        let mut picture = browser.call("Page.captureScreenshot", shot.clone())?;
        // Taking a picture can itself start a scroll, and the picture then shows it half done.
        // Now that its animations are in step, take the frame again.
        if browser.run("window.alignStage.sync()".into())? == true {
            picture = browser.call("Page.captureScreenshot", shot.clone())?;
        }
        let Some(data) = picture["data"].as_str() else { bail!("The browser took no picture.") };
        if data == previous {
            frames.last_mut().context("No first frame.")?.1 += 1;
        } else {
            let bytes = base64::engine::general_purpose::STANDARD.decode(data)?;
            frames.push((bytes.len(), 1));
            images.extend_from_slice(&bytes);
            previous = data.to_string();
            ensure!(images.len() <= 1 << 30, "That video is too big to make. Choose fewer lines.");
        }
        if n % 15 == 0 && !progress((n * 100 / total) as u8) {
            return Ok(None);
        }
    }
    head["frames"] = json!(frames);
    let head = serde_json::to_vec(&head)?;
    let mut body = (head.len() as u32).to_le_bytes().to_vec();
    body.extend(head);
    body.extend(images);
    Ok(Some(body))
}
