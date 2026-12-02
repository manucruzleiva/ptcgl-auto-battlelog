//! Match uploads to tcgkb (TrayApplicationContext.Tcgkb.cs, TcgkbService.cs; docs/ARCHITECTURE.md
//! "tcgkb account"). A tray that was never connected sends nothing. Runs on its own thread; the UI
//! gets balloons as events and sends commands.
use crate::{lock, log, session::Session};
use chrono::Utc;
use pab_core::tcgkb::{self, TcgkbApi, TcgkbConnection};
use pab_core::tokens::{self, TCGKB_ENTROPY};
use pab_core::uploads::LogUploader;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Uploads that failed for a passing reason (offline, tcgkb busy) are retried this often.
const TCGKB_EVERY: Duration = Duration::from_secs(30 * 60);
/// tcgkb answers within 30 s.
const TCGKB_TIMEOUT: Duration = Duration::from_secs(30);

/// One API call: method, full URL, headers, body, timeout. Status and body text, Err when nothing came back.
pub type Http = dyn Fn(&str, &str, &[(&str, &str)], Option<&str>, Duration) -> Result<(u16, String), String> + Send + Sync;
/// DPAPI CurrentUser protect or unprotect, with entropy.
pub type Crypt = fn(&[u8], &[u8]) -> io::Result<Vec<u8>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Click {
    SignIn,
    Consent,
    OpenAppLog,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    pub text: String,
    pub warning: bool,
    pub click: Option<Click>,
}

/// What the menu shows.
#[derive(Debug, Clone, Default)]
pub struct Status {
    pub tcgkb_last: Option<String>,
}

/// The connections, shared by the UI (menu state, token changes) and the worker.
pub struct Clients {
    pub tcgkb: TcgkbConnection<'static>,
    pub tcgkb_uploader: LogUploader,
}

enum Command {
    Tcgkb { announce: bool },
    Disconnect,
}

pub struct Uploads {
    pub clients: Arc<Clients>,
    status: Arc<Mutex<Status>>,
    tx: Sender<Command>,
    stop: Arc<AtomicBool>,
}

struct Worker {
    session: Arc<Session>,
    c: Arc<Clients>,
    status: Arc<Mutex<Status>>,
    emit: Box<dyn Fn(Notice) + Send>,
    stop: Arc<AtomicBool>,
    next_tcgkb: Instant,
    tcgkb_consent_logged: bool,
}

/// Uploads are on unless the player turned them off (None: never chosen, which means on).
pub fn tcgkb_auto(session: &Session) -> bool {
    session.read(|s| s.tcgkb_auto_upload) != Some(false)
}

impl Clients {
    pub fn new(session: &Session, http: Arc<Http>, protect: Crypt, unprotect: Crypt) -> Clients {
        let root = session.paths().root;
        // The Pokematch upload was removed: its token and state files are not needed any more.
        for f in ["pokematch-token.dat", "pokematch-uploads.json"] {
            let _ = std::fs::remove_file(root.join(f));
        }
        let h = http.clone();
        let tcgkb_api = TcgkbApi::new(move |r: &tcgkb::Request| {
            let bearer = r.bearer.as_ref().map(|b| format!("Bearer {b}"));
            let mut headers = vec![("Accept", "application/json")];
            headers.extend(bearer.as_deref().map(|b| ("Authorization", b)));
            headers.extend(r.content_type.map(|c| ("Content-Type", c)));
            h(r.method, &format!("{}{}", tcgkb::BASE_URL, r.path), &headers, r.body.as_deref(), TCGKB_TIMEOUT)
                .map(|(status, body)| tcgkb::Response { status, body })
        });
        let store = tokens::tcgkb_store(&root, Box::new(move |d| protect(d, TCGKB_ENTROPY)), Box::new(move |d| unprotect(d, TCGKB_ENTROPY)));
        Clients {
            tcgkb: TcgkbConnection::new(tcgkb_api, store, Utc::now),
            tcgkb_uploader: LogUploader::new(&root),
        }
    }
}

impl Uploads {
    /// Starts the worker: tcgkb right away and every 30 minutes.
    pub fn start(session: Arc<Session>, clients: Arc<Clients>, emit: impl Fn(Notice) + Send + 'static) -> Uploads {
        let status = Arc::new(Mutex::new(Status::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel();
        let mut w = Worker {
            session,
            c: clients.clone(),
            status: status.clone(),
            emit: Box::new(emit),
            stop: stop.clone(),
            next_tcgkb: Instant::now(),
            tcgkb_consent_logged: false,
        };
        // Not joined on exit: a request can take 30 s, and the state file is written atomically.
        std::thread::spawn(move || loop {
            let cmd = rx.recv_timeout(w.next_tcgkb.saturating_duration_since(Instant::now()));
            if w.stop.load(Ordering::SeqCst) {
                break;
            }
            match cmd {
                Err(RecvTimeoutError::Disconnected) => break,
                Ok(Command::Tcgkb { announce }) => w.tcgkb(announce),
                Ok(Command::Disconnect) => w.disconnect(),
                Err(RecvTimeoutError::Timeout) => {
                    let now = Instant::now();
                    if now >= w.next_tcgkb {
                        w.next_tcgkb = now + TCGKB_EVERY;
                        w.tcgkb(false);
                    }
                }
            }
        });
        Uploads { clients, status, tx, stop }
    }

    pub fn status(&self) -> Status {
        lock(&self.status).clone()
    }

    /// Sends the pending logs to tcgkb. announce: say what was sent (the player asked).
    pub fn upload_tcgkb(&self, announce: bool) {
        let _ = self.tx.send(Command::Tcgkb { announce });
    }

    pub fn disconnect_tcgkb(&self) {
        let _ = self.tx.send(Command::Disconnect);
    }

    /// The disclaimer was accepted: what was waiting for it goes now.
    pub fn consent_given(&self) {
        self.upload_tcgkb(false);
    }
}

impl Drop for Uploads {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl Worker {
    fn notify(&self, title: &str, text: &str, warning: bool, click: Option<Click>) {
        (self.emit)(Notice { title: title.into(), text: text.into(), warning, click });
    }

    fn tcgkb(&mut self, announce: bool) {
        if !tcgkb_auto(&self.session) || !self.c.tcgkb.is_connected() {
            return;
        }
        // The uploads carry the decklist, which the current disclaimer covers: nothing goes before it is accepted.
        if !self.session.consent() {
            if announce {
                self.notify("Please accept the disclaimer", "Accept it once to upload your matches to tcgkb. Click to read it.", true, Some(Click::Consent));
            }
            if !self.tcgkb_consent_logged {
                log::info("tcgkb uploads wait until the disclaimer is accepted.");
            }
            self.tcgkb_consent_logged = true;
            return;
        }
        self.tcgkb_consent_logged = false;
        let folder = self.session.logs_folder(self.session.game().as_ref());
        let run = match self.c.tcgkb_uploader.sync(&self.c.tcgkb, &folder) {
            Ok(Some(run)) => run,
            Ok(None) => return, // a run was already going
            Err(e) if e.is_auth() => {
                log::info("tcgkb no longer accepts this connection; match uploads stop until the player connects again.");
                self.notify(
                    "Sign in to tcgkb again",
                    "tcgkb no longer accepts this computer's connection, so your matches are not uploaded. Click to sign in.",
                    true,
                    Some(Click::SignIn),
                );
                return;
            }
            Err(e) => return log::error("Uploading matches to tcgkb failed", e),
        };
        let sent = run.uploaded + run.already_there;
        if sent > 0 || run.rejected > 0 || run.stopped_because.is_some() {
            log::info(&format!(
                "tcgkb uploads: {} new, {} already there, {} refused, {} left{}{}.",
                run.uploaded,
                run.already_there,
                run.rejected,
                run.left,
                if run.hit_limit { " (next run follows)" } else { "" },
                run.stopped_because.as_ref().map(|s| format!(" ({s})")).unwrap_or_default()
            ));
        }
        if let Some(n) = &run.newest {
            let decks = match (&n.player_deck, &n.opponent_deck) {
                (Some(p), Some(o)) => format!("{p} vs {o}, "),
                _ => String::new(),
            };
            lock(&self.status).tcgkb_last = Some(format!("{decks}{}", chrono::Local::now().format("%H:%M")));
        }
        if announce {
            if sent > 0 {
                let more = if run.left > 0 { format!("; {} more follow over the next runs.", run.left) } else { ".".into() };
                self.notify("Matches uploaded to tcgkb", &format!("{} new {} sent{more}", run.uploaded, if run.uploaded == 1 { "match" } else { "matches" }), false, None);
            } else if let Some(why) = run.stopped_because.as_ref().filter(|_| run.left > 0) {
                self.notify("Matches not uploaded yet", &format!("{why} The app tries again later."), true, None);
            } else {
                self.notify("tcgkb is up to date", "Every match is on tcgkb.", false, None);
            }
        }
        // The per-run limit: carry on right away rather than in 30 minutes.
        if run.hit_limit {
            self.next_tcgkb = Instant::now();
        }
    }

    fn disconnect(&mut self) {
        let revoked = self.c.tcgkb.disconnect();
        log::info(if revoked { "Disconnected from tcgkb." } else { "Disconnected from tcgkb (tcgkb not reached; the connection was forgotten here)." });
        if revoked {
            self.notify("Disconnected from tcgkb", "This computer is no longer connected.", false, None);
        } else {
            self.notify("Disconnected from tcgkb", "Forgotten on this computer. tcgkb could not be reached: remove this computer in your tcgkb profile.", true, None);
        }
    }
}
