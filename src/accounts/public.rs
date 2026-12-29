//! What it takes to have the page on the internet, behind a tunnel such as cloudflared: the
//! address it is reached at, limits on guessing, and previews for links sent to people.
use super::*;

/// Wrong tries allowed for one username, and from one address, before a wait.
const NAME_TRIES: u32 = 5;
const NAME_WAIT: Duration = Duration::from_secs(60);
const ADDRESS_TRIES: u32 = 20;
const ADDRESS_WAIT: Duration = Duration::from_secs(15 * 60);

pub(super) type Peer = Option<Extension<ConnectInfo<SocketAddr>>>;

/// Where a request comes from. The guard puts the visitor's own address here for a tunnel.
pub(super) fn address_of(peer: &Peer) -> String {
    peer.as_ref().map_or_else(String::new, |p| match p.0 .0.ip().to_canonical() {
        // One connection is usually given 2^64 IPv6 addresses, so they are counted as one.
        IpAddr::V6(a) => std::net::Ipv6Addr::from(u128::from(a) & !u128::from(u64::MAX)).to_string(),
        a => a.to_string(),
    })
}

/// One thing that is counted: what, how many are allowed, and for how long.
pub(super) type Count = (String, u32, Duration);

pub(super) fn by_address(peer: &Peer) -> Count {
    (format!("from {}", address_of(peer)), ADDRESS_TRIES, ADDRESS_WAIT)
}

pub(super) fn by_name(name: &str, peer: &Peer) -> Count {
    // Strangers on the internet can't lock someone out at home, or the other way round.
    let home = peer.as_ref().is_none_or(|p| crate::server::is_home(p.0 .0.ip()));
    (format!("{name} {home}"), NAME_TRIES, NAME_WAIT)
}

/// Guesses at the current password, counted by the sign-in making them: whoever has one
/// sign-in can't use up the owner's tries from another.
pub(super) fn by_session(session: &str) -> Count {
    (format!("password {session}"), NAME_TRIES, NAME_WAIT)
}

impl Accounts {
    /// Counts a try before it is checked, so many at once don't all get through.
    pub(super) fn attempt(&self, counts: &[Count]) -> Result<(), Failure> {
        let mut wrong = self.wrong.lock().unwrap_or_else(|e| e.into_inner());
        wrong.retain(|_, (_, until)| *until > Instant::now());
        if counts.iter().any(|(key, most, _)| wrong.get(key).is_some_and(|(n, _)| n >= most)) {
            return Err(fail(StatusCode::TOO_MANY_REQUESTS, "Too many wrong tries. Wait a while."));
        }
        for (key, _, wait) in counts {
            let entry = wrong.entry(key.clone()).or_insert((0, Instant::now()));
            *entry = (entry.0 + 1, Instant::now() + *wait);
        }
        Ok(())
    }

    /// Takes back the count of a try that turned out right.
    pub(super) fn forgive(&self, counts: &[Count]) {
        let mut wrong = self.wrong.lock().unwrap_or_else(|e| e.into_inner());
        for (key, _, _) in counts {
            if let Some(entry) = wrong.get_mut(key) {
                entry.0 = entry.0.saturating_sub(1);
            }
        }
    }

    /// The address the page has on the internet, such as `https://music.example.com`.
    pub(crate) fn public_url(&self) -> Option<String> {
        self.data().public.clone()
    }

    /// The address of a tunnel on another machine, when the owner named one.
    pub(crate) fn tunnel(&self) -> Option<IpAddr> {
        self.data().tunnel
    }
}

/// An address as typed, made into `scheme://host[:port]`. A bare name means https.
fn tidy(typed: &str) -> Result<Option<String>, Failure> {
    let typed = typed.trim().to_ascii_lowercase();
    if typed.is_empty() {
        return Ok(None);
    }
    let (scheme, host) = typed.split_once("://").unwrap_or(("https", &typed));
    let host = host.trim_end_matches('/');
    let plain = |c: char| c.is_ascii_alphanumeric() || ".-:[]".contains(c);
    if !matches!(scheme, "https" | "http") || host.is_empty() || host.len() > 200 || !host.chars().all(plain) {
        return Err(bad("An address looks like https://music.example.com, with nothing after it."));
    }
    Ok(Some(format!("{scheme}://{host}")))
}

/// The tunnel's address as typed. Only a machine at home can be one, and this computer
/// needs no naming.
fn tidy_tunnel(typed: &str) -> Result<Option<IpAddr>, Failure> {
    let typed = typed.trim().trim_start_matches('[').trim_end_matches(']');
    if typed.is_empty() {
        return Ok(None);
    }
    let address = typed.parse::<IpAddr>().ok().map(|a| a.to_canonical());
    let address = address.filter(|a| crate::server::is_home(*a) && !a.is_loopback());
    address.map(Some).ok_or_else(|| bad("The tunnel's address is its IP on your home network, such as 192.168.0.20."))
}

#[derive(Deserialize)]
struct Address {
    url: String,
    /// Left out, it stays as it is.
    tunnel: Option<String>,
}

async fn set_public(State(app): State<Arc<App>>, Extension(who): Extension<Who>, Json(wanted): Json<Address>) -> Result<StatusCode, Failure> {
    who.only_owner()?;
    let public = tidy(&wanted.url)?;
    let tunnel = wanted.tunnel.as_deref().map(tidy_tunnel).transpose()?;
    let mut data = app.accounts.data();
    data.public = public;
    if let Some(tunnel) = tunnel {
        data.tunnel = tunnel;
    }
    app.accounts.keep(&data)?;
    Ok(StatusCode::NO_CONTENT)
}

/* ---------- Pages and their previews ---------- */

const PAGE: &str = include_str!("../../web/account.html");

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The sign-in page, saying what a link to it should look like when posted somewhere.
fn page(app: &App, headers: &HeaderMap, title: &str, text: &str, picture: &str) -> Response {
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let base = app.accounts.public_url().unwrap_or_else(|| format!("http://{host}"));
    let tags = [("og:site_name", "AlignLyrics"), ("og:type", "website"), ("og:title", title), ("og:description", text), ("og:image", &format!("{base}{picture}"))]
        .map(|(name, content)| format!("<meta property=\"{name}\" content=\"{}\">\n", escaped(content)))
        .concat();
    let tags = format!("{tags}<meta name=\"twitter:card\" content=\"summary\">\n<meta name=\"theme-color\" content=\"#7a536a\">\n</head>");
    ([(header::CACHE_CONTROL, "no-store"), (header::REFERRER_POLICY, "no-referrer")], Html(PAGE.replacen("</head>", &tags, 1))).into_response()
}

const ABOUT: &str = "Synced lyrics, karaoke and lyrics videos.";

async fn front(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    page(&app, &headers, "AlignLyrics", ABOUT, "/og.png")
}

/// Who made an invite that still works. Looking does not use it up.
fn inviter(app: &App, code: &str) -> Option<(String, String)> {
    let data = app.accounts.data();
    let at = data.invite(code, now()).ok()?;
    let by = data.accounts.iter().find(|a| a.id == data.invites[at].by)?;
    Some((by.id.clone(), by.name.clone()))
}

async fn invited(State(app): State<Arc<App>>, UrlPath(code): UrlPath<String>, headers: HeaderMap) -> Response {
    match inviter(&app, &code) {
        Some((id, name)) => {
            let picture = if app.accounts.picture_file(&id).is_file() { format!("/join/{code}/picture") } else { "/og.png".into() };
            page(&app, &headers, &format!("{name} invited you to AlignLyrics"), ABOUT, &picture)
        }
        None => page(&app, &headers, "AlignLyrics", ABOUT, "/og.png"),
    }
}

/// The inviter's picture, for someone holding their invite.
async fn inviter_picture(State(app): State<Arc<App>>, UrlPath(code): UrlPath<String>) -> Result<Response, Failure> {
    let bytes = inviter(&app, &code).and_then(|(id, _)| std::fs::read(app.accounts.picture_file(&id)).ok());
    let bytes = bytes.ok_or_else(|| fail(StatusCode::NOT_FOUND, "No picture."))?;
    Ok(([(header::CONTENT_TYPE, "image/jpeg")], bytes).into_response())
}

/// Asked for by someone who isn't signed in, and by the sites that make previews.
pub(super) fn open(path: &str) -> bool {
    matches!(path, "/accounts" | "/og.png") || path.starts_with("/join/") || path.starts_with("/credits/")
}

pub(super) fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/accounts", get(front))
        .route("/credits/{code}", get(front))
        .route("/join/{code}", get(invited))
        .route("/join/{code}/picture", get(inviter_picture))
        .route("/og.png", get(|| async { ([(header::CONTENT_TYPE, "image/png")], &include_bytes!("../../web/og.png")[..]) }))
        .route("/api/account/public", put(set_public))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_public_address() {
        assert_eq!(tidy(" Music.Example.com/ ").unwrap().as_deref(), Some("https://music.example.com"));
        assert_eq!(tidy("http://10.0.0.2:8317").unwrap().as_deref(), Some("http://10.0.0.2:8317"));
        assert_eq!(tidy("  ").unwrap(), None);
        for wrong in ["ftp://a.b", "https://a.b/path", "https://user@a.b", "a b", "https://"] {
            assert!(tidy(wrong).is_err(), "{wrong}");
        }
        assert_eq!(tidy_tunnel(" 192.168.0.20 ").unwrap(), Some("192.168.0.20".parse().unwrap()));
        assert_eq!(tidy_tunnel("::ffff:10.0.0.2").unwrap(), Some("10.0.0.2".parse().unwrap()));
        assert_eq!(tidy_tunnel("").unwrap(), None);
        for wrong in ["127.0.0.1", "::1", "8.8.8.8", "192.168.0.20:80", "tunnel.local"] {
            assert!(tidy_tunnel(wrong).is_err(), "{wrong}");
        }
        assert_eq!(escaped("<a \"b\"&>"), "&lt;a &quot;b&quot;&amp;&gt;");
    }
}
