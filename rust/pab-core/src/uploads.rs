//! The tcgkb upload queue (LogUploader.cs, PtcglAccountScanner.cs): every tracked match goes to
//! tcgkb once. Its state file is the C# tray's, byte for byte, so an upgrade sends nothing twice.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::log_file_name;
use crate::seal_summary::SealSummary;
use crate::tcgkb::{self, TcgkbConnection, TcgkbError, UploadResponse};
use crate::{file_ops, net_json};

/// A battle log is a few dozen KB; a bigger file is never sent as evidence.
pub const MAX_EVIDENCE_BYTES: u64 = tcgkb::MAX_EVIDENCE_BYTES;
/// The client's name for Build & Battle, as a seal's queue or format.
pub const BUILD_AND_BATTLE: &str = "BuildAndBattle";

/// A tracked match (a match id and a result other than EXPORTED) whose files are small enough to send.
pub fn is_evidence(s: &SealSummary) -> bool {
    if s.match_id.as_deref().is_none_or(str::is_empty) || s.result.as_deref().is_none_or(|r| r == "EXPORTED") || s.player_name.as_deref().is_none_or(str::is_empty) {
        return false;
    }
    let small = |p: &Path| std::fs::metadata(p).is_ok_and(|m| m.len() <= MAX_EVIDENCE_BYTES);
    small(&s.log_file) && s.seal_file.as_deref().is_none_or(small)
}

/// Build & Battle matches are never sent to tcgkb (it keeps no record of them); the local log stays.
pub fn is_build_and_battle(s: &SealSummary) -> bool {
    s.queue.as_deref() == Some(BUILD_AND_BATTLE) || s.format.as_deref() == Some(BUILD_AND_BATTLE)
}

fn txt_files(folder: &Path) -> Vec<PathBuf> {
    let Ok(dir) = std::fs::read_dir(folder) else { return Vec::new() };
    dir.flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("txt")) && p.is_file())
        .collect()
}

fn load_json<T: for<'de> Deserialize<'de> + Default>(path: &Path) -> T {
    file_ops::try_read_small_text(path, 16 * 1024 * 1024)
        .filter(|t| t.trim_start().starts_with('{'))
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------------------- tcgkb

pub const TCGKB_STATE_FILE_NAME: &str = "tcgkb-uploads.json";
pub const TCGKB_MAX_PER_RUN: usize = 50;
/// Keys kept in the state file: far more than a player's logs folder holds.
const MAX_KEYS: usize = 50_000;

/// tcgkb-uploads.json: the sealed logs already sent, by key, so each is sent once.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LogUploadState {
    /// Accepted by tcgkb (new or already there).
    pub uploaded: Vec<String>,
    /// Refused as invalid: sending it again would be refused again.
    pub rejected: Vec<String>,
    /// deckSha256 of the decks tcgkb has: later matches with one send only the seal's hash.
    pub decks: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UploadRun {
    pub uploaded: usize,
    pub already_there: usize,
    pub rejected: usize,
    /// Eligible logs left for a later run (the per-run limit, or a stop).
    pub left: usize,
    /// The run stopped at the limit with logs left: the caller may run again right away.
    pub hit_limit: bool,
    /// Why the run stopped early (tcgkb unreachable, busy...).
    pub stopped_because: Option<String>,
    /// tcgkb's answer to the newest log sent in this run.
    pub newest: Option<UploadResponse>,
}

/// One sealed log as tcgkb stores it: match, seat and sealing key.
pub fn tcgkb_key(s: &SealSummary) -> String {
    format!("{}|{}|{}", s.match_id.as_deref().unwrap_or(""), s.player_account_hash.as_deref().unwrap_or(""), s.key_id)
}

/// The folder's sealed logs of a tracked match, not Build & Battle, not in done, newest first.
pub fn tcgkb_pending(logs_folder: &Path, done: &HashSet<String>) -> Vec<SealSummary> {
    let mut found: Vec<SealSummary> = txt_files(logs_folder)
        .iter()
        .filter(|f| log_file_name::parse(&f.to_string_lossy()).is_some())
        .filter_map(|f| SealSummary::try_read(f))
        .filter(|s| s.player_account_hash.is_some() && is_evidence(s) && !is_build_and_battle(s) && !done.contains(&tcgkb_key(s)))
        .collect();
    found.sort_by(|a, b| b.sealed_utc.cmp(&a.sealed_utc).then_with(|| b.log_file.cmp(&a.log_file)));
    found
}

pub struct LogUploader {
    state_path: PathBuf,
    running: Mutex<()>,
}

impl LogUploader {
    pub fn new(state_folder: &Path) -> Self {
        LogUploader { state_path: state_folder.join(TCGKB_STATE_FILE_NAME), running: Mutex::new(()) }
    }

    pub fn state_path(&self) -> &Path {
        &self.state_path
    }

    /// The saved state, or an empty one when missing or unreadable (logs are then offered again: harmless).
    pub fn load_state(&self) -> LogUploadState {
        load_json(&self.state_path)
    }

    /// Uploads what is pending. Ok(None) when a run is already going. Err only when the connection
    /// is gone; other tcgkb errors end the run early (stopped_because).
    pub fn sync(&self, connection: &TcgkbConnection, logs_folder: &Path) -> Result<Option<UploadRun>, TcgkbError> {
        let Ok(_running) = self.running.try_lock() else { return Ok(None) };
        let mut run = UploadRun::default();
        let mut state = self.load_state();
        let done: HashSet<String> = state.uploaded.iter().chain(&state.rejected).cloned().collect();
        let pending = tcgkb_pending(logs_folder, &done);
        // Where the run stopped: that log and the ones after it are left for later.
        let mut stop = pending.len();
        for (i, s) in pending.iter().enumerate() {
            if i >= TCGKB_MAX_PER_RUN {
                run.hit_limit = true;
                stop = i;
                break;
            }
            let known = s.deck_sha256.as_ref().is_some_and(|d| state.decks.contains(d));
            // moved or deleted since the scan
            let Ok(log) = tcgkb::build_evidence(s, !known) else { continue };
            let outcome = connection.upload_log(&log);
            match outcome {
                Ok(r) => {
                    if r.added { run.uploaded += 1 } else { run.already_there += 1 }
                    state.uploaded.push(tcgkb_key(s));
                    // Each deck is sent once; if tcgkb turns out not to have it any more, the next match sends it again.
                    if let Some(d) = &s.deck_sha256 {
                        state.decks.retain(|x| x != d);
                        if r.deck_ref.is_some() {
                            state.decks.push(d.clone());
                        }
                    }
                    run.newest.get_or_insert(r);
                }
                Err(e) if e.is_auth() => {
                    self.save_state(&mut state);
                    return Err(e);
                }
                // Refused for good: a broken log, or a PTCGL account that is another tcgkb user's.
                Err(e) if e.code == "invalid_log" || e.code == "claimed_by_other" => {
                    run.rejected += 1;
                    state.rejected.push(tcgkb_key(s));
                }
                Err(e) if e.code == "not_claimed" => {} // a tcgkb from before automatic claims: kept for later
                Err(e) => {
                    run.stopped_because = Some(e.message);
                    self.save_state(&mut state);
                    stop = i;
                    break;
                }
            }
            self.save_state(&mut state);
        }
        run.left = pending.len() - stop;
        Ok(Some(run))
    }

    fn save_state(&self, state: &mut LogUploadState) {
        for list in [&mut state.uploaded, &mut state.rejected, &mut state.decks] {
            if list.len() > MAX_KEYS {
                list.drain(..list.len() - MAX_KEYS);
            }
        }
        // not saved: the same logs are offered again next run, and tcgkb takes them again
        let _ = file_ops::write_atomic(&self.state_path, net_json::to_string(state).as_bytes());
    }
}
