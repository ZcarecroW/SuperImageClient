//! Nucleo line icons (classic outline, licensed to the project owner; see ATTRIBUTION.md),
//! rasterised at run time so they stay sharp at every display scaling.
//!
//! Every icon has two drawings of the same motif: a 16 px grid and a 24 px grid. The pixel
//! size an icon covers is snapped to the nearest whole multiple of one of the grids (at most a
//! fifth off), rasterised white at exactly that size, cached per (icon, pixels), tinted when
//! painted, and painted on whole pixels with nearest filtering so one texel is one pixel.

use std::collections::HashMap;
use std::sync::Mutex;

use egui::{Color32, Rect, TextureHandle, TextureOptions, pos2, vec2};
use resvg::{tiny_skia, usvg};

macro_rules! icons {
    ($($variant:ident => $file:literal),* $(,)?) => {
        /// The icons the app uses. Their files live in `assets/icons/{16,24}/`.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Icon { $($variant),* }

        impl Icon {
            fn svg(self, grid: u32) -> &'static str {
                match (self, grid) {
                    $((Icon::$variant, 16) => include_str!(concat!("../../../assets/icons/16/", $file, ".svg")),)*
                    $((Icon::$variant, _) => include_str!(concat!("../../../assets/icons/24/", $file, ".svg")),)*
                }
            }

            /// Every icon, for tests.
            pub const ALL: &[Icon] = &[$(Icon::$variant),*];
        }
    };
}

icons! {
    Create => "ai-generated-img",
    Library => "image",
    Models => "3d-model",
    Queue => "bullet-list",
    Tools => "magic-wand",
    Claude => "chat-bot",
    Stats => "statistics",
    Settings => "gear",
    Add => "e-add",
    Close => "e-remove",
    Search => "zoom",
    Star => "star",
    Heart => "heart",
    Trash => "bin",
    Download => "download",
    Upload => "upload",
    Copy => "copy-2",
    Refresh => "refresh",
    Play => "button-play",
    Pause => "button-pause",
    ChevronDown => "ctrl-down",
    ChevronRight => "ctrl-right",
    Info => "info",
    Warning => "warning-sign",
    Check => "check",
    Dice => "dice",
    Lock => "lock",
    Compare => "compare-items",
    Folder => "folder",
    Tag => "tag",
    Eye => "eye",
    Translate => "translation",
    Chat => "chat",
    Send => "send",
    Swap => "swap-horizontal",
    Expand => "expand",
    Scissors => "scissors",
    User => "user",
    Pen => "pen",
    Lineage => "split-branch",
    Grid => "grid-view",
    Sun => "sun",
    Moon => "moon",
    Monitor => "pc-monitor",
    Command => "command",
    Cloud => "cloud",
    Credits => "coins",
    Gems => "jewel",
    Video => "video",
    OpenExternal => "launch",
}

/// The pixel size to rasterise at: the whole multiple of 16 or 24 nearest to what `points`
/// covers at `pixels_per_point` (the smaller on a tie), and the grid it is drawn from.
pub fn snapped_pixels(pixels_per_point: f32, points: f32) -> (u32, u32) {
    let wanted = (points * pixels_per_point).clamp(12.0, 256.0);
    let pixels = (12..=256u32)
        .filter(|px| px.is_multiple_of(16) || px.is_multiple_of(24))
        .min_by(|a, b| (*a as f32 - wanted).abs().total_cmp(&(*b as f32 - wanted).abs()).then(a.cmp(b)))
        .unwrap_or(16);
    // Prefer the 24 grid where both divide (more detail).
    let grid = if pixels.is_multiple_of(24) { 24 } else { 16 };
    (pixels, grid)
}

fn rasterise(icon: Icon, pixels: u32, grid: u32) -> Option<egui::ColorImage> {
    let svg = icon.svg(grid).replace("currentColor", "#ffffff");
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default(), &usvg::Resolvers::default()).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(pixels, pixels)?;
    let size = tree.size();
    let scale = (pixels as f32 / size.width()).min(pixels as f32 / size.height());
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    Some(egui::ColorImage::from_rgba_premultiplied([pixels as usize, pixels as usize], pixmap.data()))
}

/// Textures per (icon, pixels), kept in the context's memory: textures belong to one context.
type Cache = std::sync::Arc<Mutex<HashMap<(Icon, u32), TextureHandle>>>;

fn texture(ctx: &egui::Context, icon: Icon, pixels: u32, grid: u32) -> Option<TextureHandle> {
    let cache: Cache = ctx.data_mut(|data| data.get_temp_mut_or_default::<Cache>(egui::Id::unique("icon-cache")).clone());
    let mut map = cache.lock().ok()?;
    if let Some(handle) = map.get(&(icon, pixels)) {
        return Some(handle.clone());
    }
    let image = rasterise(icon, pixels, grid)?;
    let handle = ctx.load_texture(format!("icon-{icon:?}-{pixels}"), image, TextureOptions::NEAREST);
    map.insert((icon, pixels), handle.clone());
    Some(handle)
}

/// Paints `icon` centred in `rect`, about `points` large, tinted `color`, on whole pixels.
pub fn paint(ui: &egui::Ui, rect: Rect, icon: Icon, points: f32, color: Color32) {
    let ppp = ui.ctx().pixels_per_point();
    let (pixels, grid) = snapped_pixels(ppp, points);
    let Some(handle) = texture(ui.ctx(), icon, pixels, grid) else { return };
    let side = pixels as f32 / ppp;
    let center = rect.center();
    // Snap the corner to the pixel grid so texels land on pixels.
    let corner = pos2(((center.x - side / 2.0) * ppp).round() / ppp, ((center.y - side / 2.0) * ppp).round() / ppp);
    let target = Rect::from_min_size(corner, vec2(side, side));
    ui.painter().image(handle.id(), target, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), color);
}

/// An icon as a widget of its own (for labels and rows).
pub fn show(ui: &mut egui::Ui, icon: Icon, points: f32, color: Color32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(points, points), egui::Sense::hover());
    paint(ui, rect, icon, points, color);
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_parses_and_renders_at_both_grids() {
        for icon in Icon::ALL {
            for grid in [16, 24] {
                let image = rasterise(*icon, grid, grid).unwrap_or_else(|| panic!("{icon:?} at {grid} did not render"));
                let covered = image.pixels().iter().filter(|pixel| pixel.a() > 0).count();
                assert!(covered > 4, "{icon:?} at {grid} is empty");
            }
        }
    }

    #[test]
    fn snapped_sizes_are_whole_multiples_of_their_grid_and_close_to_the_wish() {
        for ppp in [1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0] {
            for points in [16.0f32, 18.0, 20.0, 24.0] {
                let (pixels, grid) = snapped_pixels(ppp, points);
                assert_eq!(pixels % grid, 0, "{points} pt at {ppp}");
                let wanted = points * ppp;
                assert!((pixels as f32 - wanted).abs() <= wanted * 0.2 + 0.01, "{points} pt at {ppp} gave {pixels} px");
            }
        }
    }
}
