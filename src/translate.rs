//! Translating lines with the service picked in the settings.
use crate::deepl::{DeepL, Language};
use crate::sources::{agent, Error};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;
use ureq::http::Response;
use ureq::{Agent, Body};

const GOOGLE: &str = "https://translate.googleapis.com";
/// Characters sent to Google at once.
const GOOGLE_BATCH: usize = 3000;
/// Lines a local model is given at once. More and it starts dropping some.
const OLLAMA_BATCH: usize = 12;

/// What the services without a list of their own are offered in.
const LANGUAGES: [(&str, &str); 38] = [
    ("AR", "Arabic"), ("BG", "Bulgarian"), ("ZH-CN", "Chinese (simplified)"), ("ZH-TW", "Chinese (traditional)"),
    ("HR", "Croatian"), ("CS", "Czech"), ("DA", "Danish"), ("NL", "Dutch"), ("EN", "English"), ("ET", "Estonian"),
    ("FI", "Finnish"), ("FR", "French"), ("DE", "German"), ("EL", "Greek"), ("HE", "Hebrew"), ("HI", "Hindi"),
    ("HU", "Hungarian"), ("ID", "Indonesian"), ("IT", "Italian"), ("JA", "Japanese"), ("KO", "Korean"),
    ("LV", "Latvian"), ("LT", "Lithuanian"), ("NO", "Norwegian"), ("FA", "Persian"), ("PL", "Polish"),
    ("PT", "Portuguese"), ("RO", "Romanian"), ("RU", "Russian"), ("SR", "Serbian"), ("SK", "Slovak"),
    ("SL", "Slovenian"), ("ES", "Spanish"), ("SV", "Swedish"), ("TH", "Thai"), ("TR", "Turkish"),
    ("UK", "Ukrainian"), ("VI", "Vietnamese"),
];

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Service {
    #[default]
    Google,
    Ollama,
    LibreTranslate,
    DeepL,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub service: Service,
    pub ollama_url: String,
    /// Empty for the first model Ollama has.
    pub ollama_model: String,
    pub libre_url: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            service: Service::Google,
            ollama_url: "http://127.0.0.1:11434".into(),
            ollama_model: String::new(),
            libre_url: "http://127.0.0.1:5000".into(),
        }
    }
}

pub struct Translator {
    pub file: PathBuf,
    pub deepl: DeepL,
    /// Set only by tests.
    pub google: Option<String>,
    /// The owner's settings, for other accounts: where this computer looks for a translator is
    /// only the owner's to say.
    pub addresses: Option<PathBuf>,
}

fn other(message: impl ToString) -> Error {
    Error::Other(message.to_string())
}

/// The answer's JSON, or what `service` said went wrong.
fn read<T: serde::de::DeserializeOwned>(service: &str, sent: Result<Response<Body>, ureq::Error>) -> Result<T, Error> {
    let response = sent.map_err(|e| other(format!("Could not reach {service}. Is it running? ({e})")))?;
    let status = response.status().as_u16();
    let mut body = response.into_body();
    if status == 429 {
        return Err(other(format!("{service} says there were too many requests. Try again later.")));
    }
    if !(200..300).contains(&status) {
        let said = body.read_json::<serde_json::Value>().ok();
        let said = said.as_ref().and_then(|v| v["error"].as_str()).unwrap_or("no reason given");
        return Err(other(format!("{service} said {status}: {said}")));
    }
    body.read_json().map_err(|e| other(format!("{service}'s answer made no sense: {e}")))
}

/// A local model can take minutes to load and answer on a slow computer.
fn patient() -> Agent {
    Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(600)))
        .build()
        .into()
}

fn name_of(code: &str) -> &str {
    LANGUAGES.iter().find(|(c, _)| c.eq_ignore_ascii_case(code)).map_or(code, |(_, name)| name)
}

#[derive(Deserialize)]
struct Model {
    name: String,
}

impl Translator {
    pub fn settings(&self) -> Settings {
        let read = |file: &PathBuf| -> Settings {
            serde_json::from_str(&std::fs::read_to_string(file).unwrap_or_default()).unwrap_or_default()
        };
        let mut settings = read(&self.file);
        if let Some(owners) = &self.addresses {
            let owners = read(owners);
            (settings.ollama_url, settings.libre_url) = (owners.ollama_url, owners.libre_url);
        }
        settings
    }

    pub fn save(&self, settings: &Settings) -> std::io::Result<()> {
        if let Some(folder) = self.file.parent() {
            std::fs::create_dir_all(folder)?;
        }
        crate::library::write_secret(&self.file, serde_json::to_string_pretty(settings)?)
    }

    /// The models Ollama has, or none when it isn't running.
    pub fn models(&self, url: &str) -> Vec<String> {
        #[derive(Deserialize)]
        struct Tags {
            models: Vec<Model>,
        }
        let quick: Agent = Agent::config_builder().timeout_global(Some(Duration::from_secs(3))).build().into();
        let tags = read::<Tags>("Ollama", quick.get(format!("{}/api/tags", url.trim_end_matches('/'))).call());
        tags.map(|t| t.models.into_iter().map(|m| m.name).collect()).unwrap_or_default()
    }

    pub fn languages(&self) -> Result<Vec<Language>, Error> {
        let settings = self.settings();
        match settings.service {
            Service::DeepL => self.deepl.languages(),
            Service::LibreTranslate => {
                let url = format!("{}/languages", settings.libre_url.trim_end_matches('/'));
                let found: Vec<Language> = read("LibreTranslate", agent().get(url).call())?;
                Ok(found.into_iter().map(|l| Language { code: l.code.to_uppercase(), name: l.name }).collect())
            }
            Service::Google | Service::Ollama => {
                Ok(LANGUAGES.iter().map(|(c, n)| Language { code: (*c).into(), name: (*n).into() }).collect())
            }
        }
    }

    /// One translation per line, in order.
    pub fn translate(&self, lines: &[String], lang: &str) -> Result<Vec<String>, Error> {
        let settings = self.settings();
        match settings.service {
            Service::DeepL => self.deepl.translate(lines, lang),
            Service::Google => self.google(lines, lang),
            Service::Ollama => self.ollama(&settings, lines, lang),
            Service::LibreTranslate => libre(&settings.libre_url, lines, lang),
        }
    }

    /// Google's free address. It wants no key and promises nothing.
    fn google(&self, lines: &[String], lang: &str) -> Result<Vec<String>, Error> {
        let base = self.google.as_deref().unwrap_or(GOOGLE);
        // Google writes Chinese as zh-CN and zh-TW, everything else in lower case.
        let lang = match lang.split_once('-') {
            Some((first, region)) if first.eq_ignore_ascii_case("zh") => format!("zh-{region}"),
            _ => lang.to_lowercase(),
        };
        let ask = |text: &str| -> Result<String, Error> {
            let url = format!("{base}/translate_a/single?client=gtx&sl=auto&tl={lang}&dt=t");
            let answer: serde_json::Value = read("Google", agent().post(url).send_form([("q", text)]))?;
            // [[["translated", "original", ...], ...], ...], split by sentence.
            let parts = answer[0].as_array().ok_or_else(|| other("Google's answer made no sense."))?;
            Ok(parts.iter().filter_map(|p| p[0].as_str()).collect())
        };
        let mut out = vec![];
        let mut batch: Vec<&str> = vec![];
        for (i, line) in lines.iter().enumerate() {
            batch.push(line);
            let size: usize = batch.iter().map(|l| l.len() + 1).sum();
            if size < GOOGLE_BATCH && i + 1 < lines.len() {
                continue;
            }
            let joined = ask(&batch.join("\n"))?;
            let split: Vec<&str> = joined.trim_end_matches('\n').split('\n').collect();
            if split.len() == batch.len() {
                out.extend(split.iter().map(|l| l.trim().to_string()));
            } else {
                // Lines were run together, so ask for them one by one.
                for line in &batch {
                    out.push(ask(line)?.trim().to_string());
                }
            }
            batch.clear();
        }
        Ok(out)
    }

    fn ollama(&self, settings: &Settings, lines: &[String], lang: &str) -> Result<Vec<String>, Error> {
        #[derive(Deserialize)]
        struct Message {
            content: String,
        }
        #[derive(Deserialize)]
        struct Answer {
            message: Message,
        }
        #[derive(Deserialize)]
        struct Numbered {
            translations: Vec<String>,
        }
        let url = settings.ollama_url.trim_end_matches('/');
        let model = match settings.ollama_model.trim() {
            "" => self.models(url).into_iter().next().ok_or_else(|| {
                other("Ollama isn't running or has no model. Start it and pull one, for example: ollama pull gemma3")
            })?,
            model => model.to_string(),
        };
        let agent = patient();
        let ask = |batch: &[String]| -> Result<Option<Vec<String>>, Error> {
            let prompt = format!(
                "Translate these {count} song lyric lines into {language}. Keep the slang, swearing and tone. \
                 Answer with JSON: {{\"translations\": [...]}} holding exactly {count} strings, one for each line, \
                 in order.\n\n{lines}",
                count = batch.len(),
                language = name_of(lang),
                lines = serde_json::json!(batch),
            );
            let count = batch.len();
            let body = serde_json::json!({
                "model": model,
                "stream": false,
                // Frees the memory soon after the last batch.
                "keep_alive": "1m",
                "options": { "temperature": 0.2 },
                "format": {
                    "type": "object",
                    "properties": {
                        "translations": { "type": "array", "items": { "type": "string" }, "minItems": count, "maxItems": count }
                    },
                    "required": ["translations"]
                },
                "messages": [{ "role": "user", "content": prompt }]
            });
            let answer: Answer = read("Ollama", agent.post(format!("{url}/api/chat")).send_json(body))?;
            let numbered = serde_json::from_str::<Numbered>(&answer.message.content).ok();
            Ok(numbered.map(|n| n.translations).filter(|t| t.len() == batch.len()))
        };
        let mut out = vec![];
        for batch in lines.chunks(OLLAMA_BATCH) {
            match ask(batch)? {
                Some(done) => out.extend(done),
                None => {
                    for line in batch {
                        let done = ask(std::slice::from_ref(line))?;
                        out.extend(done.ok_or_else(|| other(format!("{model} didn't answer as asked. Try another model.")))?);
                    }
                }
            }
        }
        Ok(out)
    }
}

fn libre(url: &str, lines: &[String], lang: &str) -> Result<Vec<String>, Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Answer {
        translated_text: Vec<String>,
    }
    let url = url.trim_end_matches('/');
    // Its own codes are matched without caring about case.
    let known: Vec<Language> = read("LibreTranslate", agent().get(format!("{url}/languages")).call())?;
    let code = known.iter().find(|l| l.code.eq_ignore_ascii_case(lang)).map(|l| l.code.clone());
    let code = code.ok_or_else(|| other(format!("This LibreTranslate has no model for {}.", name_of(lang))))?;
    let body = serde_json::json!({ "q": lines, "source": "auto", "target": code, "format": "text" });
    let answer: Answer = read("LibreTranslate", patient().post(format!("{url}/translate")).send_json(body))?;
    if answer.translated_text.len() != lines.len() {
        return Err(other("LibreTranslate left some lines out."));
    }
    Ok(answer.translated_text)
}
