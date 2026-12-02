//! The "tcgkb account" submenu (TrayApplicationContext.Tcgkb.cs).
//! The uploads themselves run on the uploads thread (crate::uploads).
use super::{Click, Tray};
use crate::uploads::{self, Notice};
use crate::win::dialogs;
use crate::win::notify_icon::BalloonIcon;
use crate::win::popup::Item;
use crate::win::shell;
use crate::log;
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum AccountAction {
    SignIn,
    Auto,
    UploadNow,
    Disconnect,
}

use AccountAction as A;

impl Tray {
    /// The submenu; `item(text, enabled, checked, action)` gives each an id.
    pub(super) fn account_menu(&self, item: &mut dyn FnMut(&str, bool, bool, AccountAction) -> Item) -> Item {
        let s = &self.session;
        let u = &self.uploads;
        let status = u.status();
        let consent = s.consent();

        let connected = u.clients.tcgkb.is_connected();
        let auto = uploads::tcgkb_auto(s);
        let mut tcgkb = vec![Item::label(match u.clients.tcgkb.user_name().filter(|_| connected) {
            Some(name) => crate::clip(&format!("Connected as {name}"), 60),
            None if connected => "Connected".into(),
            None => "Not connected".into(),
        })];
        if connected {
            tcgkb.extend([Item::Separator, item("Upload my matches automatically", true, auto, A::Auto)]);
            if auto {
                tcgkb.push(item("Upload matches now", true, false, A::UploadNow));
                if !consent {
                    tcgkb.push(Item::label("Waiting: accept the disclaimer"));
                } else if let Some(last) = &status.tcgkb_last {
                    tcgkb.push(Item::label(crate::clip(&format!("Last upload: {last}"), 90)));
                }
            }
            tcgkb.extend([Item::Separator, item("Disconnect", true, false, A::Disconnect)]);
        } else {
            tcgkb.push(item("Sign in to tcgkb...", true, false, A::SignIn));
        }

        Item::Sub { text: "tcgkb account".into(), items: tcgkb }
    }

    pub(super) fn run_account(&self, a: AccountAction) {
        match a {
            A::SignIn => self.sign_in_tcgkb(),
            A::Auto => {
                let on = !uploads::tcgkb_auto(&self.session);
                self.session.update(|x| x.tcgkb_auto_upload = Some(on));
                log::info(&format!("Automatic match upload to tcgkb turned {}.", if on { "on" } else { "off" }));
                if on {
                    self.uploads.upload_tcgkb(true);
                }
            }
            A::UploadNow => self.uploads.upload_tcgkb(true),
            A::Disconnect => {
                if self.modal(|| dialogs::confirm(self.owner(), "Disconnect from tcgkb? Your PTCGL accounts and matches stay on tcgkb.", false)) {
                    self.uploads.disconnect_tcgkb();
                }
            }
        }
    }

    pub(super) fn on_upload_notice(&self, n: Notice) {
        let click = n.click.map(|c| -> Click {
            match c {
                uploads::Click::SignIn => Rc::new(|t: &Tray| t.sign_in_tcgkb()),
                uploads::Click::Consent => Rc::new(|t: &Tray| t.ask_consent()),
                uploads::Click::OpenAppLog => Rc::new(|t: &Tray| {
                    shell::open_text(&log::file_path().unwrap_or_else(|| t.session.paths().tray_log_file));
                }),
            }
        });
        self.balloon(&n.title, &n.text, if n.warning { BalloonIcon::Warning } else { BalloonIcon::Info }, click);
    }

    /// Sign-in is the only step: every PTCGL account in this computer's sealed logs is taken as the
    /// player's (tcgkb claims it with the first upload) and uploads are on by default.
    pub(super) fn sign_in_tcgkb(&self) {
        if self.uploads.clients.tcgkb.is_connected() || !self.can_open_window() {
            return;
        }
        let text = "Sign in to tcgkb.app to upload your matches?\n\n\
            Your browser opens tcgkb.app, where you sign in and approve this computer. The app never sees your password.\n\n\
            From then on, after each match the app sends tcgkb the sealed battle log and your decklist; the matches already in your logs folder go too. \
            Every PTCGL account that plays on this computer is added to your tcgkb account. The logs contain both players' names, your deck and every play of the match. \
            You can turn uploads off or disconnect any time in the tcgkb account menu.";
        if !self.modal(|| dialogs::confirm(self.owner(), text, false)) {
            return;
        }
        let clients = self.uploads.clients.clone();
        self.window(move |p| {
            if crate::ui::connect_tcgkb(clients).is_some() {
                p.post(super::Event::Run(Box::new(|t: &Tray| {
                    log::info(&format!("Signed in to tcgkb; automatic match upload {}.", if uploads::tcgkb_auto(&t.session) { "on" } else { "off" }));
                    t.refresh_standing(true);
                    t.uploads.upload_tcgkb(true);
                })));
            }
        });
    }

    /// Not signed in: right after a first install the sign-in opens by itself; a player who
    /// installed before sign-in was the only step (or never finished it) is offered it once.
    pub(super) fn offer_sign_in(&self, first_run: bool) {
        if self.uploads.clients.tcgkb.is_connected() {
            return;
        }
        if first_run {
            return self.sign_in_tcgkb();
        }
        if self.session.read(|s| s.tcgkb_sign_in_offered) {
            return;
        }
        self.session.update(|s| s.tcgkb_sign_in_offered = true);
        self.balloon(
            "Sign in to tcgkb",
            "Sign in once and your matches go to tcgkb.app by themselves: stats, meta and leaderboard. Click to sign in.",
            BalloonIcon::Info,
            Some(Rc::new(|t: &Tray| t.sign_in_tcgkb())),
        );
    }
}
