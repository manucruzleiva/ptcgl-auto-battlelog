//! Pokémon sprites for deck archetypes, the same as tcgkb.app shows (src/lib/utils/deckSprite.ts in
//! tcgkb): Limitless' sprite of the archetype's main Pokémon, "Dragapult ex" -> dragapult,
//! "Hop's Zacian ex" -> zacian, "Mega Absol ex" -> absol-mega; two for an archetype Limitless names
//! after two Pokémon ("Dragapult Dusknoir"), and a Substitute doll for an unknown deck.
// shortcut: a copy of deckSprite.ts; a new pair or override there needs adding here too.

const BASE: &str = "https://r2.limitlesstcg.net/pokemon/gen9/";
/// tcgkb's name for a deck its classifier couldn't identify.
const UNKNOWN_DECK: &str = "Unknown";

/// Names whose sprite can't be derived from the archetype name.
const OVERRIDES: &[(&str, &str)] = &[("Teal Mask Ogerpon ex", "ogerpon"), ("Iron Thorns ex", "iron-thorns"), ("Raging Bolt ex", "raging-bolt")];

/// Archetypes shown with two sprites, as on play.limitlesstcg.com/decks.
const PAIRS: &[(&str, [&str; 2])] = &[
    ("Alakazam Dusknoir", ["alakazam", "dusknoir"]),
    ("Alakazam Dudunsparce", ["alakazam", "dudunsparce"]),
    ("Dragapult Dusknoir", ["dragapult", "dusknoir"]),
    ("Dragapult Blaziken", ["dragapult", "blaziken"]),
    ("Dragapult Dudunsparce", ["dragapult", "dudunsparce"]),
    ("Starmie Froslass", ["starmie-mega", "froslass"]),
    ("Starmie Dusknoir", ["starmie-mega", "dusknoir"]),
    ("Lopunny Dusknoir", ["lopunny-mega", "dusknoir"]),
    ("Lopunny Dudunsparce", ["lopunny-mega", "dudunsparce"]),
    ("Lucario Hariyama", ["lucario-mega", "hariyama"]),
    ("Kangaskhan Bouffalant", ["kangaskhan-mega", "bouffalant"]),
    ("Absol Audino", ["absol-mega", "audino-mega"]),
    ("Grimmsnarl Froslass", ["grimmsnarl", "froslass"]),
    ("Team Rocket's Mewtwo ex", ["mewtwo", "spidops"]),
];

const ROTOM_FORMS: &[&str] = &["Fan", "Wash", "Heat", "Frost", "Mow"];
const REGIONAL_FORMS: &[(&str, &str)] = &[("Alolan", "alola"), ("Galarian", "galar"), ("Hisuian", "hisui"), ("Paldean", "paldea")];

fn plain(c: char) -> char {
    match c {
        'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'í' | 'ì' | 'î' | 'ï' => 'i',
        'ó' | 'ò' | 'ô' | 'ö' | 'õ' => 'o',
        'ú' | 'ù' | 'û' | 'ü' => 'u',
        'ñ' => 'n',
        'ç' => 'c',
        c => c,
    }
}

/// Limitless' sprite name for an archetype's main Pokémon.
pub fn slug(deck: &str) -> String {
    if let Some((_, s)) = OVERRIDES.iter().find(|(d, _)| *d == deck) {
        return s.to_string();
    }
    let mut name = deck.trim();
    for suffix in [" ex", " EX", " V", " VSTAR", " VMAX", " GX"] {
        if let Some(n) = name.strip_suffix(suffix) {
            name = n.trim_end();
            break;
        }
    }
    let mega = name.starts_with("Mega ");
    if mega {
        name = &name[5..];
    }
    // A trainer's Pokémon keeps only the Pokémon: Hop's Zacian, Team Rocket's Murkrow, N's Zoroark.
    if let Some(i) = name.rfind("'s ").or_else(|| name.rfind("’s ")) {
        name = name[i..].split_once(' ').map_or(name, |(_, rest)| rest).trim_start();
    }
    let mut form = String::new();
    if let Some((first, rest)) = name.split_once(char::is_whitespace) {
        if rest == "Rotom" && ROTOM_FORMS.contains(&first) {
            form = first.to_lowercase();
        } else if let Some((_, f)) = REGIONAL_FORMS.iter().find(|(r, _)| *r == first) {
            form = f.to_string();
        }
        if !form.is_empty() {
            name = rest.trim_start();
        }
    }
    let mut slug = String::new();
    for c in name.chars().map(plain).flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let mut slug = slug.trim_end_matches('-').to_string();
    if !form.is_empty() {
        slug = format!("{slug}-{form}");
    }
    if mega {
        slug.push_str("-mega");
    }
    slug
}

/// The deck's sprite URLs: two for an archetype named after two Pokémon (the second drawn smaller),
/// else one; tcgkb's Substitute doll for an unknown deck.
pub fn urls(deck: &str, tcgkb_base: &str) -> Vec<String> {
    if deck == UNKNOWN_DECK {
        return vec![format!("{tcgkb_base}/sprites/substitute.png")];
    }
    match PAIRS.iter().find(|(d, _)| *d == deck) {
        Some((_, pair)) => pair.iter().map(|s| format!("{BASE}{s}.png")).collect(),
        None => vec![format!("{BASE}{}.png", slug(deck))],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_match_tcgkb() {
        for (deck, want) in [
            ("Dragapult ex", "dragapult"),
            ("Hop's Zacian ex", "zacian"),
            ("Team Rocket's Murkrow", "murkrow"),
            ("N's Zoroark ex", "zoroark"),
            ("Mega Absol ex", "absol-mega"),
            ("Mega Kangaskhan ex", "kangaskhan-mega"),
            ("Fan Rotom", "rotom-fan"),
            ("Alolan Ninetales", "ninetales-alola"),
            ("Teal Mask Ogerpon ex", "ogerpon"),
            ("Flabébé", "flabebe"),
            ("Mr. Mime", "mr-mime"),
        ] {
            assert_eq!(slug(deck), want, "{deck}");
        }
    }

    #[test]
    fn pairs_and_unknown() {
        assert_eq!(urls("Alakazam Dudunsparce", "https://tcgkb.app"), [format!("{BASE}alakazam.png"), format!("{BASE}dudunsparce.png")]);
        assert_eq!(urls("Unknown", "https://tcgkb.app"), ["https://tcgkb.app/sprites/substitute.png"]);
        assert_eq!(urls("Mega Rayquaza ex", "x"), [format!("{BASE}rayquaza-mega.png")]);
    }
}
