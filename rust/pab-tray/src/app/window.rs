//! The status and settings window (StatusWindow.cs), in egui: the menu's items laid out in pages,
//! plus a home page with the player's matches and their place on the tcgkb ladder. The tray builds
//! a snapshot (the same items as the menu) and hands it to the window thread; a click hands the
//! item's action back, so the menu and the window cannot disagree. The window keeps no data.
use super::images;
use super::menu::{Action, Builder};
use super::{Event, Poster, Tray};
use crate::app::accounts::AccountAction;
use crate::win::popup::Item;
use crate::win::shell;
use crate::{lock, log, status_icons, VERSION};
use chrono::{DateTime, Duration as Days, Local, NaiveDateTime};
use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Sense, Stroke};
use pab_core::daemon_monitor::TrayHealth;
use pab_core::ladder_status::{LadderStatus, DISPUTED};
use pab_core::log_file_name;
use pab_core::tcgkb::{self, Account, Accounts, Hit, MatchDetail, UploadedMatch};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

const MAX_LISTED_MATCHES: usize = 100;
const LADDER_URL: &str = "https://tcgkb.app/leaderboard";

// StatusWindow.Palette: dark, with tcgkb's yellow as the accent.
const SURFACE: Color32 = Color32::from_rgb(0x12, 0x16, 0x1C);
const CARD: Color32 = Color32::from_rgb(0x17, 0x1C, 0x23);
const RAISE: Color32 = Color32::from_rgb(0x1E, 0x24, 0x2D);
const BORDER: Color32 = Color32::from_rgb(0x23, 0x2A, 0x34);
const TEXT: Color32 = Color32::from_rgb(0xE8, 0xEC, 0xF2);
const MUTED: Color32 = Color32::from_rgb(0xC9, 0xD1, 0xDB);
const SECONDARY: Color32 = Color32::from_rgb(0x9A, 0xA4, 0xB2);
const ACCENT: Color32 = Color32::from_rgb(0xF5, 0xC5, 0x18);
const ON_ACCENT: Color32 = Color32::from_rgb(0x14, 0x17, 0x1C);
const TRACK: Color32 = Color32::from_rgb(0x2C, 0x34, 0x40);
const GOOD: Color32 = Color32::from_rgb(0x56, 0xD3, 0x64);
const BAD: Color32 = Color32::from_rgb(0xF4, 0x70, 0x67);
// tcgkb's win and loss colours, so a result reads the same in the client and on the site.
const WIN: Color32 = Color32::from_rgb(0x7F, 0xB4, 0xFF);
const LOSS: Color32 = Color32::from_rgb(0xF2, 0xA0, 0x66);
const LINE: Color32 = Color32::from_rgb(0x2A, 0x32, 0x40);
/// The donation heart on tcgkb.app.
const SPONSOR: Color32 = Color32::from_rgb(0xF4, 0x72, 0xB6);

/// A battle log in the logs folder, from its file name, or a match uploaded from another PC.
#[derive(Clone)]
pub(super) struct Match {
    result: &'static str,
    opponent: Option<String>,
    local_time: NaiveDateTime,
    path: PathBuf,
    /// The tcgkb log id of an upload with no file here, usually played on another PC (it opens on
    /// tcgkb.app); None for a file here.
    web: Option<String>,
    /// The same match on tcgkb (here or on another PC): decks, order, turns, prizes. Clicking a
    /// match that has it opens it on tcgkb.app.
    sheet: Option<Arc<UploadedMatch>>,
}

/// How far apart this PC's file name and tcgkb's end time of one match may be.
const SAME_MATCH_SECONDS: i64 = 120;

/// What the window shows, made on the tray thread.
struct Snapshot {
    version: String,
    dot: [u8; 3],
    status: String,
    lines: Vec<String>,
    /// Disclaimer, game folder, open logs folder, open last log; the first id is in the accent colour.
    home: Vec<Item>,
    primary: u32,
    update: Option<String>,
    /// "Check for updates now", always visible under the version.
    check_updates: Option<u32>,
    /// Read every frame: an update being downloaded or installed shows a progress bar.
    update_progress: Option<crate::updates::Progress>,
    /// Signed in to tcgkb (the name may be empty).
    user: Option<String>,
    /// Streamer mode: the player's own names stay off the window.
    streamer: bool,
    sign_in: Option<u32>,
    auto_upload: Option<(u32, bool)>,
    /// "Pause saving matches": its id and whether saving is on (not paused).
    saving: (u32, bool),
    last_upload: Option<String>,
    me: Option<Accounts>,
    matches: Arc<Vec<Match>>,
    tcgkb: Item,
    settings: Vec<Item>,
    updates: Vec<Item>,
    help: Vec<Item>,
    /// By item id - 1.
    actions: Vec<Action>,
}

/// The window's side of an open window.
struct Shared {
    snap: Mutex<Arc<Snapshot>>,
    ctx: Mutex<Option<egui::Context>>,
    close: AtomicBool,
    focus: AtomicBool,
}

impl Shared {
    fn repaint(&self) {
        if let Some(c) = lock(&self.ctx).as_ref() {
            c.request_repaint();
        }
    }
}

/// A listed folder, its time and its matches.
type Listed = (PathBuf, SystemTime, Arc<Vec<Match>>);

/// The tray's side.
#[derive(Default)]
pub(super) struct WindowState {
    open: RefCell<Option<Arc<Shared>>>,
    /// The listed folder and its time: a file added, renamed or deleted changes the folder's time.
    matches: RefCell<Option<Listed>>,
    me: RefCell<Option<Accounts>>,
    me_at: Cell<Option<Instant>>,
    me_busy: Cell<bool>,
}

impl Tray {
    pub(super) fn show_window(&self) {
        if !self.session.consent() {
            return self.ask_consent();
        }
        if let Some(w) = self.win.open.borrow().as_ref() {
            w.focus.store(true, Ordering::SeqCst);
            return w.repaint();
        }
        let shared = Arc::new(Shared { snap: Mutex::new(Arc::new(self.snapshot())), ctx: Mutex::default(), close: AtomicBool::new(false), focus: AtomicBool::new(false) });
        let s = shared.clone();
        let opened = self.window(move |p| {
            let mut view = View { page: Page::Home, detail: None, filter: None, focused: false, opened: Some(Instant::now()), poster: p.clone() };
            crate::ui::show_main([880.0, 600.0], [820.0, 500.0], move |ui| view.draw(ui, &s));
            p.post(Event::Run(Box::new(|t: &Tray| drop(t.win.open.borrow_mut().take()))));
        });
        if opened {
            *self.win.open.borrow_mut() = Some(shared);
            self.refresh_standing(false);
        }
    }

    /// A window may open now; with the status window open it closes for the other and comes back after.
    pub(super) fn can_open_window(&self) -> bool {
        !crate::ui::busy() || self.win.open.borrow().is_some()
    }

    /// Closes the status window to make way for another; true when it was open.
    pub(super) fn make_way(&self) -> bool {
        let open = self.win.open.borrow();
        if let Some(w) = open.as_ref() {
            w.close.store(true, Ordering::SeqCst);
            w.repaint();
        }
        open.is_some()
    }

    /// Shows the current state in an open window. Cheap enough for every event.
    pub(super) fn refresh_window(&self) {
        let Some(w) = self.win.open.borrow().clone() else { return };
        *lock(&w.snap) = Arc::new(self.snapshot());
        w.repaint();
    }

    /// The PTCGL accounts and ladder from tcgkb, at most once a minute unless forced.
    // shortcut: not refreshed after an upload run like the C# tray; the window asks again when it gets focus.
    pub(super) fn refresh_standing(&self, force: bool) {
        let w = &self.win;
        if !self.uploads.clients.tcgkb.is_connected() {
            *w.me.borrow_mut() = None;
            return;
        }
        if w.me_busy.get() || (!force && w.me_at.get().is_some_and(|t| t.elapsed() < Duration::from_secs(60))) {
            return;
        }
        w.me_busy.set(true);
        let (clients, poster) = (self.uploads.clients.clone(), self.poster.clone());
        std::thread::spawn(move || {
            let r = clients.tcgkb.get_accounts();
            poster.post(Event::Run(Box::new(move |t: &Tray| {
                t.win.me_busy.set(false);
                match r {
                    Ok(me) => {
                        *t.win.me.borrow_mut() = Some(me);
                        t.win.me_at.set(Some(Instant::now()));
                    }
                    Err(e) if e.is_auth() => *t.win.me.borrow_mut() = None,
                    Err(e) => log::info(&format!("tcgkb accounts not read: {e}")),
                }
                t.refresh_window();
            })));
        });
    }

    fn snapshot(&self) -> Snapshot {
        let s = &self.session;
        let mut b = Builder::default();
        let p = self.menu_parts(&mut b);
        let id_of = |b: &Builder, a: Action| b.actions.iter().position(|x| *x == a).map(|i| i as u32 + 1);
        let health = self.last.borrow().as_ref().map_or(TrayHealth::Idle, |r| r.decision.health);
        let status = self.last.borrow().as_ref().map_or_else(|| "Starting...".to_string(), |r| r.decision.summary.clone());
        let connected = self.uploads.clients.tcgkb.is_connected();
        let auto = crate::uploads::tcgkb_auto(s);
        let mut home: Vec<Item> = p.consent.into_iter().chain(p.choose_game).collect();
        let primary = item_id(&p.open_logs);
        let saving = (item_id(&p.pause), matches!(&p.pause, Item::Action { text, .. } if text.starts_with("Pause")));
        home.extend([p.open_logs, p.open_last]);
        let tcgkb = p.accounts;
        let settings = p.settings;
        let update = p.update.as_ref().map(|u| match u {
            Item::Sub { text, .. } => text.clone(),
            _ => String::new(),
        });
        let mut updates: Vec<Item> = p.update.into_iter().collect();
        updates.extend(p.updates);
        Snapshot {
            version: format!("Version {VERSION}{}", if s.portable() { " · portable" } else { "" }),
            dot: status_icons::dot_color(health).unwrap_or([0x9E, 0x9E, 0x9E]),
            status,
            lines: p.lines,
            home,
            primary,
            update,
            check_updates: id_of(&b, Action::CheckUpdates),
            update_progress: self.updates.as_ref().map(|u| u.progress()),
            user: connected.then(|| self.uploads.clients.tcgkb.user_name().unwrap_or_default()),
            streamer: s.read(|x| x.streamer_mode),
            sign_in: id_of(&b, Action::Account(AccountAction::SignIn)),
            auto_upload: id_of(&b, Action::Account(AccountAction::Auto)).map(|id| (id, auto)),
            saving,
            last_upload: self.uploads.status().tcgkb_last.filter(|_| auto),
            me: self.win.me.borrow().clone(),
            matches: with_uploads(self.local_matches(), self.win.me.borrow().as_ref().map_or(&[], |m| &m.matches[..])),
            tcgkb,
            settings,
            updates,
            help: p.help,
            actions: b.actions,
        }
    }

    /// The battle logs in the logs folder, newest first; read again only when the folder changed.
    fn local_matches(&self) -> Arc<Vec<Match>> {
        let folder = self.session.logs_folder(self.session.game().as_ref());
        let Ok(time) = std::fs::metadata(&folder).and_then(|m| m.modified()) else { return Arc::default() };
        if let Some((f, t, m)) = self.win.matches.borrow().as_ref() {
            if *f == folder && *t == time {
                return m.clone();
            }
        }
        let mut list: Vec<Match> = match std::fs::read_dir(&folder) {
            Ok(dir) => dir
                .flatten()
                .filter_map(|e| {
                    let path = e.path();
                    let n = log_file_name::parse(path.file_name()?.to_str()?)?;
                    Some(Match { result: n.result, opponent: n.opponent, local_time: n.local_time, path, web: None, sheet: None })
                })
                .collect(),
            Err(e) => {
                log::error("Could not list the battle logs", e);
                return Arc::default();
            }
        };
        list.sort_by_key(|m| std::cmp::Reverse(m.local_time));
        let list = Arc::new(list);
        *self.win.matches.borrow_mut() = Some((folder, time, list.clone()));
        list
    }
}

/// The logs on this PC plus the matches uploaded from other PCs, newest first. An upload is this
/// PC's when a file here has its result and ended within two minutes of it (the file is named at the
/// match's end, in this PC's time).
// shortcut: matched by time and result, not the seal's matchId (no file reads); exact enough for one player.
fn with_uploads(local: Arc<Vec<Match>>, uploads: &[UploadedMatch]) -> Arc<Vec<Match>> {
    if uploads.is_empty() {
        return local;
    }
    let same = |m: &Match, r: &'static str, t: NaiveDateTime| m.result == r && (m.local_time - t).num_seconds().abs() <= SAME_MATCH_SECONDS;
    let mut all: Vec<Match> = local.iter().cloned().collect();
    for u in uploads {
        let Some(result) = log_file_name::RESULTS.iter().find(|r| **r == u.result).copied() else { continue };
        let Some(local_time) = DateTime::parse_from_rfc3339(&u.ended_utc).ok().map(|t| t.with_timezone(&Local).naive_local()) else { continue };
        let sheet = Some(Arc::new(u.clone()));
        match all.iter_mut().find(|m| m.web.is_none() && m.sheet.is_none() && same(m, result, local_time)) {
            Some(m) => m.sheet = sheet,
            None => all.push(Match { result, opponent: u.opponent_name.clone(), local_time, path: PathBuf::new(), web: Some(u.id.clone()), sheet }),
        }
    }
    all.sort_by_key(|m| std::cmp::Reverse(m.local_time));
    Arc::new(all)
}

fn item_id(item: &Item) -> u32 {
    match item {
        Item::Action { id, .. } => *id,
        _ => 0,
    }
}

/// The items shown as switches (StatusWindow's ToggleTag).
fn is_toggle(a: Action) -> bool {
    matches!(
        a,
        Action::ToggleNotify | Action::ToggleStartWithWindows | Action::ToggleStreamer | Action::ToggleAutoUpdate | Action::Account(AccountAction::Auto)
    )
}

/// One choice out of several (Update channel): every item an option, one ticked.
fn is_choice(items: &[Item]) -> bool {
    items.len() > 1
        && items.iter().all(|i| matches!(i, Item::Action { id, .. } if *id != 0))
        && items.iter().filter(|i| matches!(i, Item::Action { checked: true, .. })).count() == 1
}

/// "2 min ago", "3 h ago", "Yesterday", "Monday", "12 Oct".
fn when(local: NaiveDateTime, now: NaiveDateTime) -> String {
    let ago = now - local;
    if ago < Days::minutes(1) {
        "Just now".into()
    } else if ago < Days::hours(1) {
        format!("{} min ago", ago.num_minutes())
    } else if local.date() == now.date() {
        format!("{} h ago", ago.num_hours())
    } else if Some(local.date()) == now.date().pred_opt() {
        "Yesterday".into()
    } else if ago < Days::days(6) {
        local.format("%A").to_string()
    } else if local.format("%Y").to_string() == now.format("%Y").to_string() {
        local.format("%-d %b").to_string()
    } else {
        local.format("%-d %b %Y").to_string()
    }
}

/// The last seven days: matches, win rate (None without a decided match), victories.
fn week(matches: &[Match], now: NaiveDateTime) -> (usize, Option<i64>, usize) {
    let since = now - Days::days(7);
    let week: Vec<&Match> = matches.iter().filter(|m| m.local_time >= since).collect();
    let won = week.iter().filter(|m| m.result == "VICTORY").count();
    let lost = week.iter().filter(|m| m.result == "DEFEAT").count();
    let rate = (won + lost > 0).then(|| (100.0 * won as f64 / (won + lost) as f64).round() as i64);
    (week.len(), rate, won)
}

fn result_text(result: &str) -> (&'static str, Color32) {
    match result {
        "VICTORY" => ("Victory", GOOD),
        "DEFEAT" => ("Defeat", BAD),
        "NO-RESULT" => ("No result", SECONDARY),
        _ => ("Exported", SECONDARY),
    }
}

fn disputed(a: &Account) -> bool {
    a.status.as_deref() == Some(DISPUTED)
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Home,
    Matches,
    Tcgkb,
    Settings,
    Updates,
    Help,
}

/// A match opened from a list: tcgkb's view of it, or the log on this PC.
struct Detail {
    m: Match,
    data: Arc<Mutex<Loaded>>,
}

#[derive(Clone)]
enum Loaded {
    Waiting,
    Ready(Arc<MatchDetail>),
    /// The battle log on this PC (without its seal), and why tcgkb's view is missing.
    Local(Arc<String>, Option<String>),
    Failed(String),
}

/// The window thread's state: which page, which filter, which match.
struct View {
    page: Page,
    detail: Option<Detail>,
    /// None: all results; else VICTORY or DEFEAT.
    filter: Option<&'static str>,
    focused: bool,
    opened: Option<Instant>,
    poster: Poster,
}

impl View {
    fn run(&self, f: impl FnOnce(&Tray) + Send + 'static) {
        self.poster.post(Event::Run(Box::new(f)));
    }

    /// Runs an item's action on the tray thread, then shows what it changed.
    fn click(&self, snap: &Snapshot, id: u32) {
        if let Some(a) = snap.actions.get(id as usize - 1).copied() {
            self.run(move |t| {
                t.run(a);
                t.refresh_window();
            });
        }
    }

    fn draw(&mut self, ui: &mut egui::Ui, w: &Shared) {
        let ctx = ui.ctx().clone();
        lock(&w.ctx).get_or_insert_with(|| {
            ctx.style_mut_of(egui::Theme::Dark, |s| s.visuals.override_text_color = Some(TEXT));
            ctx.clone()
        });
        if w.close.load(Ordering::SeqCst) || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            return crate::ui::close(ui);
        }
        if w.focus.swap(false, Ordering::SeqCst) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        if let Some(t) = self.opened.take() {
            let ms = t.elapsed().as_millis();
            self.run(move |_| log::info(&format!("Status window opened in {ms} ms.")));
        }
        let focused = ui.input(|i| i.viewport().focused.unwrap_or(false));
        if focused && !self.focused {
            self.run(|t| t.refresh_standing(false));
        }
        self.focused = focused;
        ctx.request_repaint_after(Duration::from_secs(30)); // the matches' "2 min ago"

        let snap = lock(&w.snap).clone();
        egui::Panel::left("nav")
            .exact_size(190.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::new().fill(SURFACE).inner_margin(Margin { left: 10, right: 8, top: 12, bottom: 8 }))
            .show(ui, |ui| self.nav(ui, &snap));
        egui::CentralPanel::default()
            .frame(Frame::new().fill(SURFACE).inner_margin(Margin { left: 8, right: 20, top: 12, bottom: 8 }))
            .show(ui, |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match self.page {
                    _ if self.detail.is_some() => self.match_page(ui, &snap),
                    Page::Home => self.home(ui, &snap),
                    Page::Matches => self.matches(ui, &snap),
                    Page::Tcgkb => self.tcgkb(ui, &snap),
                    Page::Settings => self.items_page(ui, &snap, "Settings", &snap.settings),
                    Page::Updates => self.items_page(ui, &snap, "Updates", &snap.updates),
                    Page::Help => self.help_page(ui, &snap),
                });
            });
    }

    fn nav(&mut self, ui: &mut egui::Ui, snap: &Snapshot) {
        ui.spacing_mut().item_spacing.y = 2.0;
        for (name, page) in [("Home", Page::Home), ("Matches", Page::Matches), ("tcgkb", Page::Tcgkb), ("Settings", Page::Settings), ("Updates", Page::Updates), ("Help", Page::Help)] {
            let b = egui::Button::selectable(self.page == page, RichText::new(name).size(15.0)).min_size(egui::vec2(ui.available_width(), 36.0));
            if ui.add(b).clicked() {
                self.page = page;
                self.detail = None;
            }
        }
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            if let Some(p) = snap.update_progress.as_ref().and_then(|p| *crate::lock(p)) {
                let text = if p >= 1.0 { "Installing, restarting...".to_string() } else { format!("Downloading update... {:.0}%", p * 100.0) };
                ui.add(egui::ProgressBar::new(p).text(RichText::new(text).size(12.0)).desired_width(ui.available_width()));
                ui.ctx().request_repaint_after(Duration::from_millis(200));
            } else if let Some(id) = snap.check_updates {
                if ui.add(egui::Button::new("Check for updates").min_size(egui::vec2(ui.available_width(), 30.0))).clicked() {
                    self.click(snap, id);
                }
            }
            if let Some(u) = &snap.update {
                if ui.link(RichText::new(u).size(12.0).color(ACCENT)).clicked() {
                    self.page = Page::Updates;
                }
            }
            ui.label(RichText::new(&snap.version).size(12.0).color(SECONDARY));
        });
    }

    // ---- Home ----------------------------------------------------------------------------

    fn home(&mut self, ui: &mut egui::Ui, snap: &Snapshot) {
        card(ui, |ui| {
            ui.horizontal_top(|ui| {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(44.0, 44.0), Sense::hover());
                let [r, g, b] = snap.dot;
                let c = Color32::from_rgb(r, g, b);
                ui.painter().circle_filled(rect.center(), 21.0, c.gamma_multiply(0.25));
                ui.painter().circle_filled(rect.center(), 11.0, c);
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&snap.status).size(20.0).strong());
                        if snap.streamer {
                            chip(ui, "Streamer mode", true);
                        }
                    });
                    for l in &snap.lines {
                        ui.label(RichText::new(l).color(SECONDARY));
                    }
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        for item in &snap.home {
                            if let Item::Action { id, text, enabled, .. } = item {
                                if ui.add_enabled(*enabled, button(text, *id == snap.primary)).clicked() {
                                    self.click(snap, *id);
                                }
                            }
                        }
                    });
                });
            });
        });
        // Big pause/resume switches: green while on.
        ui.horizontal(|ui| {
            let (id, on) = snap.saving;
            if power_button(ui, on, "Saving matches", "Battle logs are written when a match ends").clicked() {
                self.click(snap, id);
            }
            match snap.auto_upload {
                Some((id, on)) => {
                    if power_button(ui, on, "Uploading to tcgkb", "Saved matches go to your tcgkb account").clicked() {
                        self.click(snap, id);
                    }
                }
                None => drop(power_button(ui, false, "Uploading to tcgkb", "Connect tcgkb on the tcgkb page first")),
            }
        });
        ui.add_space(8.0);
        ui.columns(2, |c| {
            self.tcgkb_summary(&mut c[0], snap);
            week_card(&mut c[1], &snap.matches);
        });
        card(ui, |ui| {
            // A row as tall as the button, and a gap under it, so "See all" stays clear of the table header.
            ui.horizontal(|ui| {
                ui.set_min_height(ui.spacing().interact_size.y);
                section(ui, "Last matches");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("See all").clicked() {
                        self.page = Page::Matches;
                    }
                });
            });
            ui.add_space(6.0);
            self.match_list(ui, snap.matches.iter().take(5), "No battle log yet. Play a match and it shows up here.");
        });
    }

    fn tcgkb_summary(&mut self, ui: &mut egui::Ui, snap: &Snapshot) {
        card(ui, |ui| {
            section(ui, "tcgkb");
            let Some(user) = &snap.user else {
                ui.label(RichText::new("Your matches stay on this PC").strong());
                ui.label(RichText::new("Sign in once and every match goes to tcgkb.app by itself: your stats, the meta and the ladder.").color(SECONDARY));
                ui.add_space(8.0);
                if let Some(id) = snap.sign_in {
                    if ui.add(button("Sign in to tcgkb...", true)).clicked() {
                        self.click(snap, id);
                    }
                }
                return;
            };
            ui.label(RichText::new(if user.is_empty() || snap.streamer { "Signed in".to_string() } else { format!("Signed in as {user}") }).strong());
            if let Some(l) = &snap.last_upload {
                ui.label(RichText::new(format!("Last upload: {l}")).color(SECONDARY));
            }
            let accounts = snap.me.as_ref().map(|m| m.accounts.as_slice()).unwrap_or_default();
            if !accounts.is_empty() {
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    for a in accounts {
                        chip(ui, shown_name(a, snap.streamer), !disputed(a));
                    }
                });
            }
            if let Some(l) = LadderStatus::from(snap.me.as_ref()) {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label(&l.title);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.label(RichText::new(&l.count).color(SECONDARY)));
                });
                bar(ui, l.progress);
            }
        });
    }

    /// The matches as a score sheet: result, decks, opponent, who went first, turns, the six Prizes
    /// taken and when. Decks, order, turns and Prizes come from tcgkb, so a match not uploaded shows dashes.
    fn match_list<'a>(&mut self, ui: &mut egui::Ui, matches: impl Iterator<Item = &'a Match>, empty: &str) {
        let now = Local::now().naive_local();
        let mut any = false;
        // Every column fixed but Decks, which takes what is left so the date never runs into the prizes.
        let mut w: [f32; 7] = [22.0, 0.0, 140.0, 52.0, 28.0, 74.0, 84.0];
        w[1] = (ui.available_width() - w.iter().sum::<f32>() - ui.spacing().item_spacing.x * 6.0).max(80.0);
        let cell = |ui: &mut egui::Ui, w: f32, t: RichText| drop(ui.add_sized([w, 20.0], egui::Label::new(t).selectable(false).truncate()));
        for m in matches {
            if !any {
                ui.horizontal(|ui| {
                    for (w, h) in w.iter().zip(["", "Decks", "Opponent", "Order", "T", "Prizes", "Played"]) {
                        cell(ui, *w, RichText::new(h.to_uppercase()).size(11.0).color(SECONDARY));
                    }
                });
                rule(ui, LINE);
            }
            any = true;
            let sh = m.sheet.as_deref();
            let counted = sh.and_then(|s| s.counted).unwrap_or(true);
            let (letter, color) = match m.result {
                "VICTORY" => ("W", WIN),
                "DEFEAT" => ("L", LOSS),
                _ => ("–", SECONDARY),
            };
            let dim = |c: Color32| if counted { c } else { c.gamma_multiply(0.45) };
            let row = ui
                .horizontal(|ui| {
                    ui.set_min_height(28.0);
                    cell(ui, w[0], RichText::new(letter).size(17.0).strong().color(dim(color)));
                    let (mine, theirs) = sh.map_or((None, None), |s| (s.player_deck.as_deref(), s.opponent_deck.as_deref()));
                    ui.allocate_ui_with_layout(egui::vec2(w[1], 26.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.set_width(w[1]);
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let tint = dim(Color32::WHITE);
                        if let Some(a) = mine {
                            images::deck(ui, a, 26.0, tint);
                            ui.label(RichText::new("vs").size(11.0).color(dim(SECONDARY)));
                            images::deck(ui, theirs.unwrap_or("Unknown"), 26.0, tint);
                            ui.add_space(4.0);
                        }
                        let decks = match (mine, theirs) {
                            (Some(a), Some(b)) => format!("{a} vs {b}"),
                            (Some(a), None) => a.to_string(),
                            _ => "–".into(),
                        };
                        ui.add(egui::Label::new(RichText::new(decks).color(dim(MUTED))).selectable(false).truncate());
                    });
                    let opp = RichText::new(m.opponent.as_deref().unwrap_or("Unknown opponent")).color(dim(TEXT));
                    cell(ui, w[2], if counted { opp } else { opp.strikethrough() });
                    let order = match sh.and_then(|s| s.went_first) {
                        Some(true) => "first",
                        Some(false) => "second",
                        None => "–",
                    };
                    cell(ui, w[3], RichText::new(order).color(dim(SECONDARY)));
                    cell(ui, w[4], RichText::new(sh.and_then(|s| s.turns).map_or("–".into(), |t| t.to_string())).strong().color(dim(TEXT)));
                    prizes(ui, sh.and_then(|s| s.prizes), counted);
                    // "other PC" is in the row's tooltip; the column has room for the date only.
                    cell(ui, w[6], RichText::new(when(m.local_time, now)).color(SECONDARY));
                })
                .response
                .interact(Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(match (&m.sheet, m.web.is_some(), counted) {
                    (_, _, false) => "Conceded on the first turn: doesn't count for win rate or Elo. Click: the match",
                    (Some(_), true, _) => "Played on another PC. Click: the match",
                    (Some(_), false, _) => "Click: the match. Right-click: the battle log file",
                    (None, _, _) => "Click: the battle log (not on tcgkb yet). Right-click: the file",
                });
            rule(ui, BORDER);
            if row.clicked() {
                self.open_match(m, ui.ctx());
            } else if row.secondary_clicked() && !m.path.as_os_str().is_empty() {
                let path = m.path.clone();
                self.run(move |_| { shell::open_text(&path); });
            }
        }
        if !any {
            ui.label(RichText::new(empty).color(SECONDARY));
        }
    }

    /// Shows a match on its own page: tcgkb's view when it has the match, else the log here.
    fn open_match(&mut self, m: &Match, ctx: &egui::Context) {
        let data = Arc::new(Mutex::new(Loaded::Waiting));
        let (slot, ctx, id, path) = (data.clone(), ctx.clone(), m.sheet.as_ref().map(|s| s.id.clone()), m.path.clone());
        self.run(move |t| {
            let clients = t.uploads.clients.clone();
            std::thread::spawn(move || {
                let got = match id {
                    Some(id) => match clients.tcgkb.get_match(&id) {
                        Ok(d) => Loaded::Ready(Arc::new(d)),
                        Err(e) => read_log(&path, Some(format!("tcgkb didn't send this match ({e})."))),
                    },
                    None => read_log(&path, Some("Not on tcgkb yet: only the battle log.".into())),
                };
                *lock(&slot) = got;
                ctx.request_repaint();
            });
        });
        self.detail = Some(Detail { m: m.clone(), data });
    }

    fn match_page(&mut self, ui: &mut egui::Ui, snap: &Snapshot) {
        let Some(d) = self.detail.as_ref() else { return };
        let m = d.m.clone();
        let loaded = lock(&d.data).clone();
        ui.horizontal(|ui| {
            if ui.button("← Back").clicked() {
                self.detail = None;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(s) = &m.sheet {
                    if ui.button("Open on tcgkb.app").clicked() {
                        let url = format!("{}/matches/{}", tcgkb::BASE_URL, s.id);
                        self.run(move |_| { shell::open(&url); });
                    }
                }
                if !m.path.as_os_str().is_empty() && ui.button("Open log file").clicked() {
                    let path = m.path.clone();
                    self.run(move |_| { shell::open_text(&path); });
                }
            });
        });
        ui.add_space(8.0);
        let d = match &loaded {
            Loaded::Ready(d) => Some(d.clone()),
            _ => None,
        };
        let sh = m.sheet.as_deref();
        let (letter, color) = match m.result {
            "VICTORY" => ("W", WIN),
            "DEFEAT" => ("L", LOSS),
            _ => ("–", SECONDARY),
        };
        let opponent = m.opponent.clone().unwrap_or_else(|| "Unknown opponent".into());
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(letter).size(30.0).strong().color(color));
                ui.add_space(6.0);
                let mine = d.as_ref().and_then(|d| d.player_deck.clone()).or_else(|| sh.and_then(|s| s.player_deck.clone()));
                let theirs = d.as_ref().and_then(|d| d.opponent_deck.clone()).or_else(|| sh.and_then(|s| s.opponent_deck.clone()));
                if let Some(a) = &mine {
                    images::deck(ui, a, 44.0, Color32::WHITE);
                    ui.label(RichText::new("vs").color(SECONDARY));
                    images::deck(ui, theirs.as_deref().unwrap_or("Unknown"), 44.0, Color32::WHITE);
                    ui.add_space(6.0);
                }
                ui.vertical(|ui| {
                    let decks = format!("{} vs {}", mine.as_deref().unwrap_or("–"), theirs.as_deref().unwrap_or("–"));
                    ui.label(RichText::new(decks).size(18.0).strong());
                    let mut line = vec![format!("vs {opponent}"), m.local_time.format("%-d %b %Y, %H:%M").to_string()];
                    if let Some(d) = &d {
                        line.extend([d.queue.clone(), d.format.clone()].into_iter().flatten().map(|x| capitalize(&x)));
                    }
                    ui.label(RichText::new(line.join(" · ")).color(SECONDARY));
                });
            });
        });
        match &loaded {
            Loaded::Waiting => drop(ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Reading the match from tcgkb...").color(SECONDARY));
            })),
            Loaded::Failed(e) => drop(ui.label(RichText::new(e).color(BAD))),
            Loaded::Local(log, note) => {
                if let Some(n) = note {
                    ui.label(RichText::new(n).color(SECONDARY));
                    ui.add_space(6.0);
                }
                log_card(ui, log, None, m.opponent.as_deref(), snap.streamer);
            }
            Loaded::Ready(d) => {
                if let Some(s) = &d.sheet {
                    card(ui, |ui| sheet_card(ui, s, &opponent, d.end_reason.as_deref()));
                }
                // Only the rival's: the player's own cards are their decklist.
                if let Some(seen) = d.seen.as_ref().filter(|x| !x.opponent.is_empty()) {
                    card(ui, |ui| seen_list(ui, &opponent, &seen.opponent));
                }
                log_card(ui, &d.log, d.player_name.as_deref(), d.opponent_name.as_deref().or(m.opponent.as_deref()), snap.streamer);
            }
        }
    }

    // ---- Matches -------------------------------------------------------------------------

    fn matches(&mut self, ui: &mut egui::Ui, snap: &Snapshot) {
        ui.horizontal(|ui| {
            heading(ui, "Matches");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                for (label, key) in [("Defeats", Some("DEFEAT")), ("Victories", Some("VICTORY")), ("All", None)] {
                    if ui.selectable_label(self.filter == key, label).clicked() {
                        self.filter = key;
                    }
                }
            });
        });
        let filter = self.filter;
        let shown = || snap.matches.iter().filter(move |m| filter.is_none_or(|f| m.result == f));
        card(ui, |ui| {
            self.match_list(ui, shown().take(MAX_LISTED_MATCHES), "No battle log here yet.");
            if shown().count() > MAX_LISTED_MATCHES {
                ui.add_space(8.0);
                ui.label(RichText::new("Older matches are in your logs folder.").color(SECONDARY));
            }
        });
    }

    // ---- tcgkb ---------------------------------------------------------------------------

    fn tcgkb(&mut self, ui: &mut egui::Ui, snap: &Snapshot) {
        heading(ui, "tcgkb");
        if snap.user.is_none() {
            card(ui, |ui| {
                ui.label(RichText::new("Sign in once. That's it.").strong());
                ui.label(
                    RichText::new(
                        "Your browser opens tcgkb.app. Approve the code and every match goes up by itself, with every PTCGL account you play on this PC. The app never sees your password.",
                    )
                    .color(SECONDARY),
                );
                ui.add_space(10.0);
                if let Some(id) = snap.sign_in {
                    if ui.add(button("Sign in to tcgkb...", true)).clicked() {
                        self.click(snap, id);
                    }
                }
            });
            return;
        }
        let list = snap.me.as_ref().map(|m| &m.accounts);
        let l = LadderStatus::from(snap.me.as_ref());
        card(ui, |ui| {
            section(ui, "Your place on the ladder");
            step(ui, true, "Signed in to tcgkb", "Only players with a tcgkb account get a row.", None);
            let has_account = l.as_ref().map(|l| l.has_account).or_else(|| list.map(|a| a.iter().any(|a| a.status.as_deref() != Some(DISPUTED)))).unwrap_or(false);
            let detail = if has_account { "Every account you play on this PC counts as yours, merged into one row." } else { "Added by itself with your first uploaded match." };
            step(ui, has_account, "PTCGL account added", detail, None);
            match &l {
                Some(l) => step(ui, l.ranked, &l.step, &l.why, Some(l.progress)),
                None => step(
                    ui,
                    false,
                    "Play 5 matches",
                    "Until then you show up at the bottom of the ladder as \"Not ranked yet\", so a few lucky wins can't top the board.",
                    Some(0.0),
                ),
            }
            ui.add_space(4.0);
            if ui.link(RichText::new("Open the ladder on tcgkb.app").color(ACCENT)).clicked() {
                self.run(|_| {
                    shell::open(LADDER_URL);
                });
            }
        });
        card(ui, |ui| {
            section(ui, "Your PTCGL accounts");
            match list {
                None => drop(ui.label(RichText::new("Asking tcgkb...").color(SECONDARY))),
                Some(a) if a.is_empty() => drop(ui.label(RichText::new("None yet: your account is added with your first uploaded match.").color(SECONDARY))),
                Some(a) => {
                    for a in a {
                        account_row(ui, a, snap.streamer);
                    }
                }
            }
        });
        // The connection itself last: the ladder is what players come here for.
        if let Item::Sub { text, items } = &snap.tcgkb {
            self.sub_card(ui, snap, text, items);
        }
    }

    // ---- Help ---------------------------------------------------------------------------

    /// The Help menu's items as a score sheet: community first, then fixes, then the rest.
    fn help_page(&self, ui: &mut egui::Ui, snap: &Snapshot) {
        // The menu item of an action: (id, text, enabled).
        fn walk(items: &[Item], snap: &Snapshot, a: Action) -> Option<(u32, String, bool)> {
            items.iter().find_map(|i| match i {
                Item::Action { id, text, enabled, .. } if *id > 0 && snap.actions.get(*id as usize - 1) == Some(&a) => Some((*id, text.clone(), *enabled)),
                Item::Sub { items, .. } => walk(items, snap, a),
                _ => None,
            })
        }
        let find = |a: Action| walk(&snap.help, snap, a);
        heading(ui, "Help");

        section(ui, "Community");
        ui.horizontal_wrapped(|ui| {
            if let Some((id, _, _)) = find(Action::Discord) {
                let logo = images::icon(ui.ctx(), "discord", images::DISCORD);
                let text = RichText::new("Join the Discord").color(ON_ACCENT).strong();
                let b = match logo {
                    Some(t) => egui::Button::image_and_text(egui::Image::new(&t).fit_to_exact_size(egui::vec2(18.0, 18.0)).tint(ON_ACCENT), text),
                    None => egui::Button::new(text),
                };
                if ui.add(b.fill(ACCENT).min_size(egui::vec2(0.0, 34.0))).clicked() {
                    self.click(snap, id);
                }
            }
            if let Some((id, _, _)) = find(Action::Donate) {
                let text = RichText::new("Donate on GitHub Sponsors").color(SPONSOR).strong();
                let b = match images::icon(ui.ctx(), "github", images::GITHUB) {
                    Some(t) => egui::Button::image_and_text(egui::Image::new(&t).fit_to_exact_size(egui::vec2(18.0, 18.0)).tint(SPONSOR), text),
                    None => egui::Button::new(text),
                };
                let b = b.stroke(Stroke::new(1.0, SPONSOR)).min_size(egui::vec2(0.0, 34.0));
                if ui.add(b).clicked() {
                    self.click(snap, id);
                }
            }
        });
        ui.add(egui::Label::new(RichText::new("Questions, ideas and news are on the tcgkb Discord. tcgkb and this app are free: a donation helps keep them running.").size(12.0).color(SECONDARY)).wrap());
        ui.add_space(18.0);

        section(ui, "Something wrong?");
        rule(ui, LINE);
        for (a, title, what, label) in [
            (Action::ReportBug, "Report a bug", "Copy the diagnostic info first, then paste it in your message on Discord.", "Open"),
            (Action::CopyDiagnostics, "Copy diagnostic info", "Versions, folders and the last errors, ready to paste.", "Copy"),
            (Action::Repair, "Repair the mod", "Puts back any missing BepInEx or plugin file. Close the game first.", "Repair"),
        ] {
            let Some((id, _, enabled)) = find(a) else { continue };
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_max_width(ui.available_width() - 110.0);
                    ui.label(RichText::new(title).strong());
                    ui.add(egui::Label::new(RichText::new(what).size(12.0).color(SECONDARY)).wrap());
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_enabled(enabled, button(label, false).min_size(egui::vec2(90.0, 28.0))).clicked() {
                        self.click(snap, id);
                    }
                });
            });
            ui.add_space(6.0);
            rule(ui, LINE);
        }
        ui.add_space(18.0);

        section(ui, "Files and folders");
        ui.horizontal_wrapped(|ui| {
            for a in [Action::OpenAppLog, Action::OpenBepInExLog, Action::OpenGameFolder, Action::OpenDataFolder, Action::ChooseGameFolder] {
                if let Some((id, text, enabled)) = find(a) {
                    if ui.add_enabled(enabled, egui::Button::new(RichText::new(text).size(13.0))).clicked() {
                        self.click(snap, id);
                    }
                }
            }
        });
        ui.add_space(18.0);

        section(ui, "About");
        ui.horizontal_wrapped(|ui| {
            for a in [Action::ProjectPage, Action::ViewDisclaimer, Action::Licenses] {
                if let Some((id, text, _)) = find(a) {
                    if ui.link(RichText::new(text).color(ACCENT)).clicked() {
                        self.click(snap, id);
                    }
                    ui.label(RichText::new("·").color(SECONDARY));
                }
            }
            ui.label(RichText::new(&snap.version).color(SECONDARY));
        });
        if let Some((id, text, _)) = find(Action::Uninstall) {
            ui.add_space(24.0);
            if ui.link(RichText::new(text).size(12.0).color(SECONDARY)).clicked() {
                self.click(snap, id);
            }
        }
    }

    // ---- Pages of menu items --------------------------------------------------------------

    /// The page's name, then its items in cards: a separator starts a new card, a submenu gets its own.
    fn items_page(&self, ui: &mut egui::Ui, snap: &Snapshot, name: &str, items: &[Item]) {
        heading(ui, name);
        let mut pending: Vec<&Item> = Vec::new();
        let flush = |ui: &mut egui::Ui, pending: &mut Vec<&Item>| {
            if !pending.is_empty() {
                card(ui, |ui| self.rows(ui, snap, pending));
                pending.clear();
            }
        };
        for item in items {
            match item {
                Item::Separator => flush(ui, &mut pending),
                Item::Sub { text, items } => {
                    flush(ui, &mut pending);
                    self.sub_card(ui, snap, text, items);
                }
                _ => pending.push(item),
            }
        }
        flush(ui, &mut pending);
    }

    fn sub_card(&self, ui: &mut egui::Ui, snap: &Snapshot, text: &str, items: &[Item]) {
        card(ui, |ui| {
            ui.label(RichText::new(text).strong());
            ui.add_space(4.0);
            if is_choice(items) {
                for item in items {
                    if let Item::Action { id, text, checked, enabled, .. } = item {
                        if ui.add_enabled(*enabled, egui::RadioButton::new(*checked, text)).clicked() && !checked {
                            self.click(snap, *id);
                        }
                    }
                }
            } else {
                self.rows(ui, snap, &items.iter().collect::<Vec<_>>());
            }
        });
    }

    fn rows(&self, ui: &mut egui::Ui, snap: &Snapshot, items: &[&Item]) {
        for item in items {
            match item {
                Item::Separator => drop(ui.separator()),
                Item::Sub { text, items } => {
                    ui.add_space(4.0);
                    ui.label(RichText::new(text.as_str()).strong());
                    self.rows(ui, snap, &items.iter().collect::<Vec<_>>());
                }
                Item::Action { id: 0, text, default, .. } => {
                    let t = RichText::new(text.as_str()).color(SECONDARY);
                    ui.label(if *default { t.strong() } else { t });
                }
                Item::Action { id, text, checked, enabled, default } => {
                    let toggle_item = snap.actions.get(*id as usize - 1).is_some_and(|a| is_toggle(*a));
                    let r = if toggle_item {
                        ui.add_enabled_ui(*enabled, |ui| toggle(ui, *checked, text)).inner
                    } else {
                        ui.add_enabled(*enabled, button(text, *default))
                    };
                    if r.clicked() {
                        self.click(snap, *id);
                    }
                    if let Some(h) = snap.actions.get(*id as usize - 1).and_then(|a| hint(*a)) {
                        ui.add(egui::Label::new(RichText::new(h).size(12.0).color(SECONDARY)).wrap());
                        ui.add_space(4.0);
                    }
                }
            }
        }
    }
}

/// What a setting does, under its switch: Full Bench's settings explain themselves, ours should too.
fn hint(a: Action) -> Option<&'static str> {
    Some(match a {
        Action::ToggleNotify => "A Windows notification each time a match's battle log is saved.",
        Action::ToggleStartWithWindows => "Opens in the tray when you log in, so no match is missed.",
        Action::ToggleStreamer => "Hides your tcgkb name and PTCGL account names in this window, for when you stream it.",
        Action::ToggleAutoUpdate => "Downloads and installs new versions by itself; you can still check now below.",
        Action::Account(AccountAction::Auto) => "Sends each match to tcgkb.app once it ends. Off: logs stay on this PC only.",
        Action::WipeLogs => "Deletes the battle logs on this PC. Matches already on tcgkb.app stay there.",
        Action::Discord => "The tcgkb community: questions, ideas and news.",
        Action::Donate => "tcgkb and this app are free. A donation on GitHub Sponsors helps keep them running.",
        Action::ReportBug => "Opens the tcgkb Discord. Copy diagnostic info first and paste it in your message.",
        _ => return None,
    })
}

// ---- Look ---------------------------------------------------------------------------------

fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(8)
        .inner_margin(Margin::symmetric(16, 14))
        .outer_margin(Margin { left: 0, right: 0, top: 0, bottom: 12 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// A full-width hairline under a table row.
/// The log on this PC without its seal; Failed when it can't be read.
fn read_log(path: &std::path::Path, note: Option<String>) -> Loaded {
    if path.as_os_str().is_empty() {
        return Loaded::Failed(note.unwrap_or_default() + " The battle log isn't on this PC.");
    }
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let text = text.trim_start_matches('\u{feff}');
            let body = text.split("-----BEGIN PTCGL-ABL SEAL").next().unwrap_or(text).trim_end();
            Loaded::Local(Arc::new(body.to_string()), note)
        }
        Err(e) => Loaded::Failed(format!("Could not read the battle log: {e}")),
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

/// Both sides side by side: order, mulligans, prizes, biggest hit; then how it ended.
fn sheet_card(ui: &mut egui::Ui, s: &tcgkb::MatchSheet, opponent: &str, end: Option<&str>) {
    section(ui, "Score sheet");
    let counted = s.counted.unwrap_or(true);
    let order = |first: Option<bool>| match first {
        Some(true) => "first",
        Some(false) => "second",
        None => "–",
    };
    let hit = |h: &Option<Hit>| h.as_ref().map_or("–".to_string(), |h| format!("{} · {}, {} (turn {})", h.damage, h.pokemon, h.attack, h.turn));
    let n = |x: Option<i64>| x.map_or("–".to_string(), |x| x.to_string());
    egui::Grid::new("sheet").num_columns(3).spacing([24.0, 8.0]).show(ui, |ui| {
        ui.label("");
        ui.label(RichText::new("YOU").size(11.0).color(SECONDARY));
        ui.label(RichText::new(opponent.to_uppercase()).size(11.0).color(SECONDARY));
        ui.end_row();
        ui.label(RichText::new("Went").color(SECONDARY));
        ui.label(order(s.went_first));
        ui.label(order(s.went_first.map(|f| !f)));
        ui.end_row();
        ui.label(RichText::new("Mulligans").color(SECONDARY));
        ui.label(n(s.mulligans));
        ui.label(n(s.opponent_mulligans));
        ui.end_row();
        ui.label(RichText::new("Prize cards").color(SECONDARY));
        prizes(ui, s.prizes, counted);
        prizes(ui, s.opponent_prizes, counted);
        ui.end_row();
        ui.label(RichText::new("Biggest hit").color(SECONDARY));
        ui.label(hit(&s.max_damage));
        ui.label(hit(&s.opponent_max_damage));
        ui.end_row();
    });
    ui.add_space(8.0);
    let mut how = vec![s.turns.map_or("– turns".into(), |t| format!("{t} turns"))];
    if let Some(e) = end {
        how.push(format!("ended by {}", end_reason(e)));
    }
    if s.sudden_death {
        how.push("Sudden Death".into());
    }
    ui.label(RichText::new(how.join(" · ")).color(MUTED));
    if !counted {
        ui.label(RichText::new("Conceded on the first turn: doesn't count for win rate or Elo.").color(SECONDARY));
    }
}

fn end_reason(r: &str) -> &str {
    match r {
        "prizes" => "Prize cards",
        "concede" => "concede",
        "afk" => "AFK",
        "timeout" => "timeout",
        "no-pokemon" => "no Pokémon left in play",
        "deck-out" => "deck out",
        other => other,
    }
}

/// The rival's cards, most copies first, in up to three columns.
fn seen_list(ui: &mut egui::Ui, opponent: &str, cards: &[tcgkb::SeenCard]) {
    section(ui, &format!("{opponent}'s cards seen"));
    ui.label(RichText::new("Copies they have at least, from what the battle log showed.").size(12.0).color(SECONDARY));
    ui.add_space(4.0);
    let mut cards: Vec<&tcgkb::SeenCard> = cards.iter().collect();
    cards.sort_by(|a, b| b.copies.cmp(&a.copies).then_with(|| a.name.cmp(&b.name)));
    let cols = if ui.available_width() > 600.0 { 3 } else { 2 };
    let per = cards.len().div_ceil(cols);
    ui.columns(cols, |c| {
        for (col, chunk) in c.iter_mut().zip(cards.chunks(per.max(1))) {
            for card in chunk {
                col.horizontal(|ui| {
                    let count = card.copies.map_or(String::new(), |n| format!("{n}×"));
                    ui.add_sized([28.0, 18.0], egui::Label::new(RichText::new(count).strong().color(ACCENT)));
                    ui.add(egui::Label::new(&card.name).truncate());
                });
            }
        }
    });
}

/// The opening-hand player that isn't `opponent`: the log's name for this PC's player.
fn me_in_log<'a>(log: &'a str, opponent: Option<&str>) -> Option<&'a str> {
    log.lines().filter_map(|l| l.trim_end().strip_suffix(" cards for the opening hand.")?.rsplit_once(" drew ").map(|(n, _)| n)).find(|n| Some(*n) != opponent)
}

/// The log in one label, coloured: turns in the accent, the player's lines blue, the rival's orange.
/// Streamer mode writes "You" for the player's name.
fn log_card(ui: &mut egui::Ui, log: &str, me: Option<&str>, opponent: Option<&str>, streamer: bool) {
    let me = me.filter(|n| log.contains(*n)).or_else(|| me_in_log(log, opponent));
    card(ui, |ui| {
        section(ui, "Battle log");
        let mut job = egui::text::LayoutJob::default();
        let font = egui::FontId::monospace(12.5);
        for line in log.lines() {
            let t = line.trim_start();
            let color = if t.ends_with("'s Turn") || t.starts_with("Turn #") {
                ACCENT
            } else if t.starts_with('•') || t.starts_with("- ") {
                SECONDARY
            } else if me.is_some_and(|n| t.starts_with(n)) {
                WIN
            } else if opponent.is_some_and(|n| t.starts_with(n)) {
                LOSS
            } else {
                MUTED
            };
            let text = match me {
                Some(n) if streamer => line.replace(n, "You"),
                _ => line.to_string(),
            };
            job.append(&(text + "\n"), 0.0, egui::TextFormat { font_id: font.clone(), color, ..Default::default() });
        }
        job.wrap.max_width = ui.available_width();
        ui.add(egui::Label::new(job).selectable(true));
    });
}

fn rule(ui: &mut egui::Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.center().y, Stroke::new(1.0, color));
}

/// Six Prize-card squares: filled for each one taken, dashed outline (here: dim) when unknown.
fn prizes(ui: &mut egui::Ui, taken: Option<i64>, counted: bool) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(74.0, 16.0), Sense::hover());
    let p = ui.painter();
    for i in 0..6 {
        let r = egui::Rect::from_min_size(rect.min + egui::vec2(i as f32 * 12.0, 1.0), egui::vec2(10.0, 14.0));
        match taken {
            Some(n) if (i as i64) < n => p.rect_filled(r, 1.0, if counted { TEXT } else { TEXT.gamma_multiply(0.45) }),
            Some(_) => p.rect_stroke(r, 1.0, Stroke::new(1.0, LINE), egui::StrokeKind::Inside),
            None => p.rect_stroke(r, 1.0, Stroke::new(1.0, LINE.gamma_multiply(0.5)), egui::StrokeKind::Inside),
        };
    }
}

fn heading(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(20.0).strong());
    ui.add_space(8.0);
}

/// A card's small upper-case heading.
fn section(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text.to_uppercase()).size(11.5).strong().color(SECONDARY));
    ui.add_space(4.0);
}

fn button(text: &str, accent: bool) -> egui::Button<'_> {
    let b = egui::Button::new(if accent { RichText::new(text).color(ON_ACCENT).strong() } else { RichText::new(text) }).min_size(egui::vec2(0.0, 28.0));
    if accent {
        b.fill(ACCENT)
    } else {
        b
    }
}

/// A large pause/resume button: green with pause bars while `on`, grey with a play triangle while
/// paused, and the state under the title. Drawn with shapes, so no font glyph is needed.
fn power_button(ui: &mut egui::Ui, on: bool, title: &str, detail: &str) -> egui::Response {
    let size = egui::vec2(((ui.available_width() - ui.spacing().item_spacing.x) / 2.0).max(200.0), 64.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let hover = response.hovered();
    let color = if on { GOOD } else { SECONDARY };
    let p = ui.painter();
    p.rect(rect, CornerRadius::same(12), if on { GOOD.gamma_multiply(if hover { 0.28 } else { 0.18 }) } else if hover { RAISE } else { CARD }, Stroke::new(1.5, color), egui::StrokeKind::Inside);
    let c = egui::pos2(rect.left() + 34.0, rect.center().y);
    p.circle_filled(c, 20.0, color);
    if on {
        for dx in [-5.0, 5.0] {
            p.rect_filled(egui::Rect::from_center_size(egui::pos2(c.x + dx, c.y), egui::vec2(5.0, 16.0)), CornerRadius::same(1), SURFACE);
        }
    } else {
        p.add(egui::Shape::convex_polygon(vec![egui::pos2(c.x - 5.0, c.y - 9.0), egui::pos2(c.x - 5.0, c.y + 9.0), egui::pos2(c.x + 9.0, c.y)], SURFACE, Stroke::NONE));
    }
    let x = rect.left() + 66.0;
    p.text(egui::pos2(x, rect.top() + 12.0), egui::Align2::LEFT_TOP, title, egui::FontId::proportional(15.0), TEXT);
    let state = if on { "ON · click to pause" } else { "PAUSED · click to resume" };
    p.text(egui::pos2(x, rect.top() + 34.0), egui::Align2::LEFT_TOP, state, egui::FontId::proportional(12.0), color);
    response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(detail)
}

/// A switch: shows `on` and reports the click; the action itself flips the setting.
fn toggle(ui: &mut egui::Ui, on: bool, text: &str) -> egui::Response {
    let mut v = on;
    ui.checkbox(&mut v, text)
}

fn bar(ui: &mut egui::Ui, progress: f64) {
    ui.add(egui::ProgressBar::new(progress as f32).desired_height(6.0).fill(ACCENT).corner_radius(CornerRadius::same(3)));
}

fn chip(ui: &mut egui::Ui, text: &str, highlight: bool) {
    Frame::new().fill(if highlight { ACCENT.gamma_multiply(0.2) } else { RAISE }).corner_radius(10).inner_margin(Margin::symmetric(8, 3)).show(ui, |ui| {
        ui.label(RichText::new(text).size(12.0).color(if highlight { ACCENT } else { MUTED }));
    });
}

/// A step towards the ladder: a check or a dot, the line, its explanation and maybe a progress bar.
fn step(ui: &mut egui::Ui, done: bool, title: &str, detail: &str, progress: Option<f64>) {
    ui.add_space(4.0);
    ui.horizontal_top(|ui| {
        mark(ui, done);
        ui.vertical(|ui| {
            ui.label(title);
            ui.add(egui::Label::new(RichText::new(detail).color(SECONDARY)).wrap());
            if let Some(p) = progress.filter(|_| !done) {
                ui.add_space(4.0);
                ui.scope(|ui| {
                    ui.set_max_width(260.0);
                    bar(ui, p);
                });
            }
        });
    });
    ui.add_space(4.0);
}

/// A step's check (done) or empty ring, drawn: the default fonts have no check mark glyph.
fn mark(ui: &mut egui::Ui, done: bool) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), Sense::hover());
    let (c, p) = (rect.center(), ui.painter());
    if done {
        p.circle_filled(c, 9.0, GOOD);
        let pts = [c + egui::vec2(-4.0, 0.0), c + egui::vec2(-1.0, 3.0), c + egui::vec2(4.5, -3.5)];
        p.line_segment([pts[0], pts[1]], Stroke::new(2.0, ON_ACCENT));
        p.line_segment([pts[1], pts[2]], Stroke::new(2.0, ON_ACCENT));
    } else {
        p.circle_stroke(c, 8.0, Stroke::new(1.5, SECONDARY));
    }
}

/// An account's PTCGL name, or a stand-in in streamer mode.
fn shown_name(a: &Account, streamer: bool) -> &str {
    if streamer { "PTCGL account" } else { a.name.as_deref().unwrap_or("PTCGL account") }
}

fn account_row(ui: &mut egui::Ui, a: &Account, streamer: bool) {
    ui.add_space(4.0);
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_max_width(ui.available_width() - 120.0);
            ui.label(shown_name(a, streamer));
            if disputed(a) {
                ui.add(egui::Label::new(RichText::new("Another tcgkb user claims this account too, so its matches count for no one. Ask on Discord to sort it out.").color(SECONDARY)).wrap());
            }
        });
    });
    ui.add_space(4.0);
}

fn week_card(ui: &mut egui::Ui, matches: &[Match]) {
    let (count, rate, won) = week(matches, Local::now().naive_local());
    card(ui, |ui| {
        section(ui, "This week");
        ui.columns(3, |c| {
            tile(&mut c[0], &count.to_string(), "matches", TEXT);
            tile(&mut c[1], &rate.map_or_else(|| "–".to_string(), |r| format!("{r}%")), "win rate", GOOD);
            tile(&mut c[2], &won.to_string(), "victories", TEXT);
        });
        ui.add_space(8.0);
        let here = matches.iter().filter(|m| m.web.is_none()).count();
        let note = match (here, matches.len() - here) {
            (0, 0) => "From the battle logs on this PC.".to_string(),
            (n, 0) => format!("{n} battle logs on this PC in all."),
            (n, o) => format!("{n} battle logs on this PC, plus {o} recent matches from tcgkb."),
        };
        ui.label(RichText::new(note).color(SECONDARY));
    });
}

fn tile(ui: &mut egui::Ui, number: &str, caption: &str, color: Color32) {
    Frame::new().fill(RAISE).corner_radius(6).inner_margin(Margin::symmetric(10, 8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(number).size(20.0).strong().color(color));
        ui.label(RichText::new(caption).size(12.0).color(SECONDARY));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap()
    }

    #[test]
    fn match_view_finds_the_player_and_drops_the_seal() {
        let log = "Setup\nAsh drew 7 cards for the opening hand.\nMisty drew 7 cards for the opening hand.\n";
        assert_eq!(me_in_log(log, Some("Misty")), Some("Ash"));
        assert_eq!(me_in_log(log, Some("Ash")), Some("Misty"));
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("log.txt");
        std::fs::write(&f, "\u{feff}Setup\nTurn # 1\n\n-----BEGIN PTCGL-ABL SEAL-----\nxyz").unwrap();
        assert!(matches!(read_log(&f, None), Loaded::Local(t, None) if *t == "Setup\nTurn # 1"));
        assert!(matches!(read_log(std::path::Path::new(""), Some("x".into())), Loaded::Failed(_)));
        assert_eq!(end_reason("no-pokemon"), "no Pokémon left in play");
    }

    #[test]
    fn when_reads_like_the_csharp_window() {
        let now = at("2026-11-25 18:00");
        assert_eq!(when(now, now), "Just now");
        assert_eq!(when(at("2026-11-25 17:59"), now), "1 min ago");
        assert_eq!(when(at("2026-11-25 17:30"), now), "30 min ago");
        assert_eq!(when(at("2026-11-25 15:00"), now), "3 h ago");
        assert_eq!(when(at("2026-11-24 23:00"), now), "Yesterday");
        assert_eq!(when(at("2026-11-23 12:00"), now), "Monday");
        assert_eq!(when(at("2026-10-12 12:00"), now), "12 Oct");
        assert_eq!(when(at("2025-10-12 12:00"), now), "12 Oct 2025");
    }

    #[test]
    fn week_counts_the_last_seven_days() {
        let m = |r: &'static str, t: &str| Match { result: r, opponent: None, local_time: at(t), path: PathBuf::new(), web: None, sheet: None };
        let now = at("2026-11-25 18:00");
        let list = [m("VICTORY", "2026-11-25 10:00"), m("DEFEAT", "2026-11-24 10:00"), m("VICTORY", "2026-11-20 10:00"), m("NO-RESULT", "2026-11-20 11:00"), m("VICTORY", "2026-11-01 10:00")];
        assert_eq!(week(&list, now), (4, Some(67), 2));
        assert_eq!(week(&[], now), (0, None, 0));
    }

    #[test]
    fn uploads_from_other_pcs_join_the_local_logs() {
        let file = |r: &'static str, t: &str| Match { result: r, opponent: None, local_time: at(t), path: PathBuf::new(), web: None, sheet: None };
        let utc = |t: &str| at(t).and_local_timezone(Local).unwrap().with_timezone(&chrono::Utc).to_rfc3339();
        let up = |id: &str, r: &str, t: &str| UploadedMatch { id: id.into(), match_id: id.into(), ended_utc: utc(t), result: r.into(), opponent_name: Some("Gary".into()), turns: Some(9), ..Default::default() };
        let local = Arc::new(vec![file("VICTORY", "2026-12-01 20:00"), file("DEFEAT", "2026-12-01 19:00")]);
        assert!(Arc::ptr_eq(&with_uploads(local.clone(), &[]), &local));
        // 20:01 is the 20:00 file; the 19:00 upload won where this PC's log lost, so it is another match
        let all = with_uploads(local.clone(), &[up("a", "VICTORY", "2026-12-01 20:01"), up("b", "VICTORY", "2026-12-01 19:00"), up("c", "DEFEAT", "2026-12-01 21:00"), up("d", "??", "2026-12-01 22:00")]);
        let ids: Vec<_> = all.iter().map(|m| m.web.as_deref()).collect();
        assert_eq!(ids, [Some("c"), None, None, Some("b")]);
        assert_eq!(all[0].opponent.as_deref(), Some("Gary"));
        // The 20:00 file here gets the tcgkb sheet of upload "a"
        assert_eq!(all[1].sheet.as_ref().map(|s| (s.id.as_str(), s.turns)), Some(("a", Some(9))));
        assert!(all[2].sheet.is_none());
    }

    #[test]
    fn only_one_ticked_option_lists_are_choices() {
        let opt = |id, checked| Item::Action { id, text: String::new(), checked, enabled: true, default: false };
        assert!(is_choice(&[opt(1, true), opt(2, false)]));
        assert!(!is_choice(&[opt(1, false), opt(2, false)]));
        assert!(!is_choice(&[Item::label("x"), opt(1, true), opt(2, false)]));
    }
}
