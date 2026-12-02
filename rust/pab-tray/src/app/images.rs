//! Pictures in the status window: the Help page's logos (baked into the exe) and the decks' Pokémon
//! sprites, downloaded once per run and kept in memory.
use crate::lock;
use eframe::egui::{self, Color32, ColorImage, Rect, Sense, TextureHandle, TextureOptions};
use pab_core::{deck_sprite, tcgkb};
use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, LazyLock, Mutex};

/// White on transparent, tinted when drawn (Simple Icons, CC0).
pub const DISCORD: &[u8] = include_bytes!("../../assets/discord.png");
pub const GITHUB: &[u8] = include_bytes!("../../assets/github.png");

/// A PNG as straight RGBA.
fn decode(png_bytes: &[u8]) -> Option<ColorImage> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(png_bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::ALPHA | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let buf = &buf[..info.buffer_size()];
    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => buf.to_vec(),
        png::ColorType::GrayscaleAlpha => buf.as_chunks::<2>().0.iter().flat_map(|&[g, a]| [g, g, g, a]).collect(),
        _ => return None,
    };
    Some(ColorImage::from_rgba_unmultiplied([info.width as usize, info.height as usize], &rgba))
}

fn cached(ctx: &egui::Context, key: &str) -> Option<TextureHandle> {
    ctx.data(|d| d.get_temp::<TextureHandle>(egui::Id::unique(("image", key))))
}

fn keep(ctx: &egui::Context, key: &str, image: ColorImage) -> TextureHandle {
    let t = ctx.load_texture(key, image, TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique(("image", key)), t.clone()));
    t
}

/// A logo baked into the exe.
pub fn icon(ctx: &egui::Context, name: &str, png_bytes: &[u8]) -> Option<TextureHandle> {
    cached(ctx, name).or_else(|| Some(keep(ctx, name, decode(png_bytes)?)))
}

/// A download: None while on its way, Some(None) when it failed (not tried again this run).
type Fetch = Option<Option<Arc<ColorImage>>>;
static FETCHED: LazyLock<Mutex<HashMap<String, Fetch>>> = LazyLock::new(Mutex::default);

fn download(url: &str) -> Option<ColorImage> {
    let mut bytes = Vec::new();
    crate::win::http::open_url(url, false).ok()?.take(1024 * 1024).read_to_end(&mut bytes).ok()?;
    decode(&bytes)
}

/// The picture at `url`; None until it has arrived, or when it can't be had.
fn remote(ctx: &egui::Context, url: &str) -> Option<TextureHandle> {
    if let Some(t) = cached(ctx, url) {
        return Some(t);
    }
    let mut fetched = lock(&FETCHED);
    match fetched.get(url) {
        Some(Some(Some(image))) => Some(keep(ctx, url, (**image).clone())),
        Some(_) => None,
        None => {
            fetched.insert(url.to_string(), None);
            let (url, ctx) = (url.to_string(), ctx.clone());
            std::thread::spawn(move || {
                let image = download(&url).map(Arc::new);
                if image.is_none() {
                    crate::log::info(&format!("No sprite from {url}."));
                }
                lock(&FETCHED).insert(url, Some(image));
                ctx.request_repaint();
            });
            None
        }
    }
}

/// A deck's Pokémon in a box `h` high and 1.7 times as wide, the partner of a two-Pokémon
/// archetype at 80% (DeckSprite.tsx on tcgkb); the deck's name on hover. Empty while they load.
pub fn deck(ui: &mut egui::Ui, deck: &str, h: f32, tint: Color32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(h * 1.7, h), Sense::hover());
    let part = h * 0.8;
    let mut x = rect.left();
    for (i, url) in deck_sprite::urls(deck, tcgkb::BASE_URL).iter().enumerate() {
        let side = if i == 0 { part } else { part * 0.8 };
        if let Some(t) = remote(ui.ctx(), url) {
            let size = t.size_vec2();
            let fit = size * (side / size.x.max(size.y));
            let at = Rect::from_center_size(egui::pos2(x + side / 2.0, rect.center().y), fit);
            ui.painter().image(t.id(), at, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), tint);
        }
        x += side + h * 0.1;
    }
    response.on_hover_text(deck)
}
