//! "Check for updates": reads the project's public releases on GitHub and says whether one is
//! newer. Only when the user presses the button, or once a day if they switch that on. The
//! request carries nothing about the user or this computer (the `User-Agent` is the fixed word
//! "zalor"), nothing is downloaded or installed, and the release page is opened only by the
//! user.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use semver::Version;
use serde::Deserialize;
use zalor_ui::Waker;
use zalor_ui::desktop_prefs::UpdateStatus;

/// Where the releases are listed.
const API: &str = "https://api.github.com/repos/tnowad/zalor/releases";
/// The only pages offered to the user.
const RELEASES_PAGE: &str = "https://github.com/tnowad/zalor/releases";
/// How long after starting, and then how often, the automatic check runs.
const FIRST_AUTO: Duration = Duration::from_secs(30);
const EVERY: Duration = Duration::from_hours(24);
const TIMEOUT: Duration = Duration::from_secs(20);
/// Far more than 30 releases take.
const MAX_ANSWER: usize = 4 * 1024 * 1024;
/// Longer than any tag of this project. A tag is shown to the user, and a version may be any
/// length.
const MAX_TAG: usize = 64;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

/// The newest release after `current`, if any. Pre-releases count only for someone who runs
/// one.
fn newer(releases: &[Release], current: &Version) -> Option<(Version, String)> {
    let (version, release) = releases
        .iter()
        .filter(|r| !r.draft && r.tag_name.len() <= MAX_TAG)
        .filter_map(|r| {
            let v = Version::parse(r.tag_name.strip_prefix('v').unwrap_or(&r.tag_name)).ok()?;
            let pre = r.prerelease || !v.pre.is_empty();
            (!pre || !current.pre.is_empty()).then_some((v, r))
        })
        .max_by(|a, b| a.0.cmp_precedence(&b.0))?;
    if version.cmp_precedence(current).is_le() {
        return None;
    }
    // The page is built here, never taken from the answer (a browser reads "%2e%2e" as "..",
    // which a prefix check misses). A tag that parsed as a version holds only letters, digits,
    // ".", "-" and "+".
    let url = format!("{RELEASES_PAGE}/tag/{}", release.tag_name);
    Some((version, url))
}

/// The body of `api`, or `None` for "404 Not Found".
async fn fetch(client: &reqwest::Client, api: &str) -> Result<Option<Vec<u8>>, String> {
    let mut answer = client
        .get(api)
        .header(reqwest::header::USER_AGENT, "zalor")
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if answer.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    // Redirects are not followed, so they are failures like the errors.
    if !answer.status().is_success() {
        return Err(format!("the server answered {}", answer.status()));
    }
    let mut body = Vec::new();
    while let Some(chunk) = answer.chunk().await.map_err(|e| e.to_string())? {
        if body.len() + chunk.len() > MAX_ANSWER {
            return Err("the answer is too large".into());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(Some(body))
}

/// The releases to compare `current` with. Someone on a final release asks for the latest
/// final one: the list holds only the newest 30, which the nightlies alone can fill.
async fn releases(
    client: &reqwest::Client,
    api: &str,
    current: &Version,
) -> Result<Vec<Release>, String> {
    let parse = |e: serde_json::Error| e.to_string();
    if current.pre.is_empty() {
        let latest = format!("{api}/latest");
        // No final release at all answers "not found".
        return match fetch(client, &latest).await? {
            Some(body) => Ok(vec![serde_json::from_slice(&body).map_err(parse)?]),
            None => Ok(Vec::new()),
        };
    }
    let body = fetch(client, &format!("{api}?per_page=30"))
        .await?
        .ok_or("no list of releases")?;
    serde_json::from_slice(&body).map_err(parse)
}

/// One check: asks `api` and compares with `current`.
fn check(api: &str, current: &str) -> UpdateStatus {
    let run = || -> Result<UpdateStatus, String> {
        let current = Version::parse(current).map_err(|e| e.to_string())?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        let client = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .redirect(reqwest::redirect::Policy::none());
        // A local fake server is not reached through a proxy.
        let client = if cfg!(test) {
            client.no_proxy()
        } else {
            client
        };
        let client = client.build().map_err(|e| e.to_string())?;
        let releases = runtime.block_on(releases(&client, api, &current))?;
        Ok(match newer(&releases, &current) {
            Some((version, url)) => UpdateStatus::Newer {
                version: version.to_string(),
                url,
            },
            None => UpdateStatus::UpToDate,
        })
    };
    run().unwrap_or_else(|e| {
        log::info!("cannot check for updates: {e}");
        UpdateStatus::Failed
    })
}

enum Msg {
    Check,
    Auto(bool),
}

/// The checker's thread and what it found.
pub struct Updates {
    tx: Sender<Msg>,
    status: Arc<Mutex<UpdateStatus>>,
}

/// Where the thread asks, and whom it tells.
struct Worker {
    api: String,
    current: String,
    status: Arc<Mutex<UpdateStatus>>,
    waker: Waker,
    /// Told of a version the automatic check found, once.
    found: Box<dyn Fn(String) + Send>,
    first: Duration,
    every: Duration,
}

impl Worker {
    fn set(&self, status: UpdateStatus) {
        *self.status.lock().unwrap_or_else(PoisonError::into_inner) = status;
        self.waker.wake();
    }

    fn run(self, rx: &Receiver<Msg>) {
        let mut auto = false;
        let mut wait = self.first;
        let mut announced = None;
        loop {
            let msg = if auto {
                match rx.recv_timeout(wait) {
                    Ok(msg) => Some(msg),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            } else {
                let Ok(msg) = rx.recv() else { return };
                Some(msg)
            };
            match msg {
                Some(Msg::Auto(on)) => auto = on,
                Some(Msg::Check) => {
                    self.set(UpdateStatus::Checking);
                    let status = check(&self.api, &self.current);
                    self.set(status);
                }
                None => {
                    wait = self.every;
                    let status = check(&self.api, &self.current);
                    // Unasked, only news is shown; a failure stays quiet.
                    if let UpdateStatus::Newer { version, .. } = &status {
                        if announced.as_ref() != Some(version) {
                            announced = Some(version.clone());
                            (self.found)(version.clone());
                        }
                        self.set(status);
                    }
                }
            }
        }
    }
}

impl Updates {
    /// Starts the checker. It does nothing until asked ([`Self::check`], [`Self::set_auto`]).
    pub fn spawn(waker: Waker, found: impl Fn(String) + Send + 'static) -> Option<Self> {
        Self::spawn_with(
            API,
            env!("CARGO_PKG_VERSION"),
            waker,
            found,
            (FIRST_AUTO, EVERY),
        )
    }

    fn spawn_with(
        api: &str,
        current: &str,
        waker: Waker,
        found: impl Fn(String) + Send + 'static,
        (first, every): (Duration, Duration),
    ) -> Option<Self> {
        let status = Arc::new(Mutex::new(UpdateStatus::Idle));
        let worker = Worker {
            api: api.to_owned(),
            current: current.to_owned(),
            status: status.clone(),
            waker,
            found: Box::new(found),
            first,
            every,
        };
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("zalor-update".into())
            .spawn(move || worker.run(&rx))
            .map_err(|e| log::warn!("cannot check for updates: {e}"))
            .ok()?;
        Some(Self { tx, status })
    }

    pub fn check(&self) {
        let _ = self.tx.send(Msg::Check);
    }

    /// The "check automatically" switch.
    pub fn set_auto(&self, on: bool) {
        let _ = self.tx.send(Msg::Auto(on));
    }

    pub fn status(&self) -> UpdateStatus {
        self.status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

#[cfg(test)]
mod tests;
