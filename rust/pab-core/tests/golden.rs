//! The Rust tray must read and write what the C# tray does, byte for byte. tests/golden was made by
//! the C# code itself (tests/RustGoldens, in a UTC time zone): regenerate it there, never by hand.

use std::fs;
use std::path::{Path, PathBuf};

use pab_core::seal_summary::SealSummary;
use pab_core::settings::Settings;
use pab_core::uploads::*;

fn golden(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden").join(name)
}

fn text(name: &str) -> String {
    fs::read_to_string(golden(name)).unwrap()
}

#[test]
fn derived_fields_match_the_csharp_tray() {
    let tsv = text("derived.tsv");
    let rows: Vec<&str> = tsv.lines().collect();
    assert_eq!(rows.len(), 7);
    for row in rows {
        let c: Vec<&str> = row.split('\t').collect();
        let log = golden("logs").join(c[0]);
        let seal = SealSummary::try_read(&log);
        match &seal {
            None => assert_eq!(&c[1..4], ["-", "-", "-"], "{row}"),
            Some(s) => {
                assert_eq!(tcgkb_key(s), c[1], "{row}");
                assert_eq!(if is_evidence(s) { "evidence" } else { "not-evidence" }, c[2], "{row}");
                assert_eq!(if is_build_and_battle(s) { "bnb" } else { "-" }, c[3], "{row}");
            }
        }
    }
}

#[test]
fn string_escapes_match_the_csharp_writer() {
    // The shape of the old Pokematch match, kept as a fixed sample of the C# writer's escapes.
    #[derive(serde::Serialize)]
    struct Deck {
        name: &'static str,
    }
    #[derive(serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Sample {
        active_deck: Deck,
        opponent_deck: &'static str,
        format: &'static str,
        games: Vec<u8>,
        date: &'static str,
        tags: Vec<u8>,
    }
    let tricky = Sample {
        active_deck: Deck { name: "Kétchum ★ \"quoted\" back\\slash / slash <tag> & 😀" },
        opponent_deck: "ctl\u{1}\u{1f}\t\n\r\u{8}\u{c}\u{7f}\u{85}\u{2028}\u{2029}end",
        format: "Bo1",
        games: vec![],
        date: "2026-10-20",
        tags: vec![],
    };
    assert_eq!(pab_core::net_json::to_string(&tricky), text("escape.json"));
}

#[test]
fn state_files_round_trip_byte_for_byte() {
    let tmp = tempfile::tempdir().unwrap();

    let uploader = LogUploader::new(&golden(""));
    let state = uploader.load_state();
    assert_eq!(state.uploaded.len(), 1);
    assert_eq!(state.decks, ["a".repeat(64)]);
    assert_eq!(pab_core::net_json::to_string(&state), text(TCGKB_STATE_FILE_NAME));


    let settings = Settings::load(&golden("settings.json"), &|m| panic!("{m}"));
    assert_eq!(settings.game_dir.as_deref(), Some("C:\\Games\\PTCGL"));
    let out = tmp.path().join("settings.json");
    settings.save(&out).unwrap();
    // settings.json is a 1.6.x file: the old Pokematch settings are read and dropped on save.
    let expected = text("settings.json").replace("  \"pokematchAutoUpload\": false,\r\n  \"pokematchSinceUtc\": null,\r\n", "");
    assert_ne!(expected, text("settings.json"));
    assert_eq!(fs::read_to_string(&out).unwrap(), expected);
}
