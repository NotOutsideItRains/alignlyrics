//! Translating lines with DeepL, using the user's own key.
use crate::sources::{agent, Error};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use ureq::http::{header, Response};
use ureq::Body;

/// DeepL takes this many texts in one request.
const BATCH: usize = 50;

pub struct DeepL {
    /// Set only by tests; otherwise the key says which server it belongs to.
    pub server: Option<String>,
    pub key_file: PathBuf,
    /// Whether `DEEPL_API_KEY` counts: it is the key of whoever runs the app.
    pub env: bool,
}

#[derive(Serialize, Deserialize)]
pub struct Language {
    #[serde(alias = "language")]
    pub code: String,
    pub name: String,
}

impl DeepL {
    fn key(&self) -> Result<String, Error> {
        let key = std::env::var("DEEPL_API_KEY").ok().filter(|_| self.env).or_else(|| std::fs::read_to_string(&self.key_file).ok());
        key.map(|k| k.trim().trim_start_matches('\u{feff}').to_string())
            .filter(|k| !k.is_empty())
            .ok_or_else(|| Error::Key("Add your DeepL API key to translate.".into()))
    }

    fn url(&self, key: &str, path: &str) -> String {
        // Keys of the old free plan end in ":fx" and have a server of their own.
        let host = if key.ends_with(":fx") { "https://api-free.deepl.com" } else { "https://api.deepl.com" };
        format!("{}{path}", self.server.as_deref().unwrap_or(host))
    }

    fn answer(response: Result<Response<Body>, ureq::Error>) -> Result<Response<Body>, Error> {
        let response = response.map_err(|e| Error::Other(format!("Could not reach DeepL: {e}")))?;
        let said = |m: &str| Err(Error::Other(m.to_string()));
        match response.status().as_u16() {
            200..=299 => Ok(response),
            401 | 403 => Err(Error::Key("DeepL didn't accept the API key.".into())),
            429 | 529 => said("DeepL is busy. Wait a moment and try again."),
            456 => said("The DeepL key's character limit has been used up."),
            status => said(&format!("DeepL said {status}.")),
        }
    }

    pub fn languages(&self) -> Result<Vec<Language>, Error> {
        let key = self.key()?;
        let request = agent()
            .get(self.url(&key, "/v2/languages?type=target"))
            .header(header::AUTHORIZATION, format!("DeepL-Auth-Key {key}"));
        let mut body = Self::answer(request.call())?.into_body();
        body.read_json().map_err(|e| Error::Other(format!("DeepL's answer made no sense: {e}")))
    }

    /// One translation per line, in order. The whole lyrics go along as context, which DeepL doesn't bill.
    pub fn translate(&self, lines: &[String], lang: &str) -> Result<Vec<String>, Error> {
        #[derive(Deserialize)]
        struct Text {
            text: String,
        }
        #[derive(Deserialize)]
        struct Answer {
            translations: Vec<Text>,
        }
        let key = self.key()?;
        let context: String = lines.join("\n").chars().take(8000).collect();
        let mut out = vec![];
        for batch in lines.chunks(BATCH) {
            let request = agent()
                .post(self.url(&key, "/v2/translate"))
                .header(header::AUTHORIZATION, format!("DeepL-Auth-Key {key}"));
            let body = serde_json::json!({ "text": batch, "target_lang": lang, "context": context });
            let mut body = Self::answer(request.send_json(body))?.into_body();
            let answer: Answer =
                body.read_json().map_err(|e| Error::Other(format!("DeepL's answer made no sense: {e}")))?;
            if answer.translations.len() != batch.len() {
                return Err(Error::Other("DeepL left some lines out.".into()));
            }
            out.extend(answer.translations.into_iter().map(|t| t.text));
        }
        Ok(out)
    }
}
