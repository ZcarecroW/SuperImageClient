//! When each model first appeared in the catalog. Supermachine's API gives no date for a model
//! (the `/models` items have no date field and come in alphabetical order), so the app notes the
//! first listing that contains a model ("first seen"), shows a NEW badge for [`NEW_FOR_MS`] and
//! sorts by it ("Newest").
//!
//! A library that never saw a listing of a kind (classic, premium, video) has no history for it:
//! those models are its "initial batch". They never count as new, and their order comes from
//! [`START_ORDER_GENERAL`] and [`START_ORDER_PREMIUM`], copied once from the "New" tab of the
//! model picker on supermachine.art (newest first). Each gets a synthetic date before
//! [`START_ORDER_AT`]: the newest the latest, models not in the lists an older one.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::{ModelKind, RemoteId};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// How long a model counts as new after it was first seen.
pub const NEW_FOR_MS: i64 = 14 * DAY_MS;
/// When the start order was copied: 2026-12-02 00:00 UTC (Unix ms).
pub const START_ORDER_AT: i64 = 1_796_169_600_000;
/// The distance between two neighbours of the start order.
const START_STEP_MS: i64 = 60_000;

/// The "General" models of supermachine.art's model picker, "New" tab, newest first, as read on
/// 2026-12-02.
pub const START_ORDER_GENERAL: &[&str] = &[
    "Supermachine Vega Text",
    "Supermachine Vega",
    "Supermachine Nova",
    "Supermachine NextGen",
    "Lumina 2",
    "Supermachine Dream",
    "Supermachine One",
    "Shuttle Aesthetic",
    "Shuttle Diffusion",
    "Flux",
    "Flux Anime",
    "Flux Reality",
    "Truality Engine",
    "Analog Madness",
    "Animagine XL",
    "Hassaku Hentai",
    "Photo Shock",
    "Sweet Anime",
    "Amateur Photos",
    "Asian Beauty",
    "Dreamshaper V8",
    "Realistic Vision 6.0",
    "Epic Photos",
    "Face Bomb",
    "Juggernaut Reborn",
    "Real Person",
    "Absolute Reality",
    "Majestic Realism",
    "Perfect Deliberate",
    "Ether Mix",
    "True Engine",
    "Waifu Diffusion",
    "Supermachine Photo",
    "Crystal Clear XL",
    "Horror Mix",
    "Lah Mystery XL",
    "Supermachine Pro",
    "Babes",
    "Pixel Art",
    "Colorful Diffusion",
    "Mystery ModelXL",
    "Supermachine AbstractXL",
    "DreamshaperXL",
    "MBBXL Alpha",
    "Cute Diffusion v2",
    "Introducing SDXL",
    "Grainy Film",
    "Super Portrait",
    "Cute Wave",
    "CyberRealistic",
    "YiffyMix",
    "Supermachine Comic",
    "Supermachine Manga",
    "Supermachine Reality",
    "Epic Realism",
    "Ghost Mix",
    "Supermachine General",
    "Cine Diffusion",
    "Cute Diffusion",
    "Deliberate",
    "Realistic Vision",
    "Coloring Book Style",
    "Stable Diffusion 1.5",
    "Supermachine Anime",
    "Eza",
    "Riku Mega",
    "Stable Diffusion 1.4",
    "Supermachine Overnight",
    "Website Design",
    "Dreamshaper",
    "Protogen V3.4",
    "Redream",
    "Portrait Plus",
    "Vintedois",
    "Wavyfusion",
    "Midjourney PaperCut",
    "Redshift Diffusion",
    "Anything V3",
    "Midjourney (Improved)",
];

/// The "Premium" models of the same picker, "New" tab, newest first, as read on 2026-12-02.
pub const START_ORDER_PREMIUM: &[&str] = &[
    "Qwen Image 3.0 Pro",
    "Qwen Image 3.0",
    "P-Image Ideogram",
    "Seedream 5.0 Pro",
    "Grok Imagine Image Quality",
    "GPT Image 2",
    "Wan 2.7 Image",
    "Grok Imagine Image Pro",
    "Qwen Image 2.0",
    "Qwen Image 2.0 Pro",
    "Recraft V4 Vector",
    "Nano Banana 2 (Gemini 3.1)",
    "Seedream 5.0 Lite",
    "Grok Imagine Image",
    "Riverflow 2.0 Fast",
    "Seedream 4.5",
    "Wan 2.6",
    "Flux.2 [pro]",
    "P-Image 1.0",
    "P-Image Edit 1.0",
    "Flux.2 [dev]",
    "Flux.2 [flex]",
    "Nano Banana 2",
    "HiDream-i1 Full",
    "Imagen 4 Fast",
    "Imagen 4 Ultra",
    "Flux 1.1 Pro",
    "Flux 1.1 Pro Ultra",
    "Flux.1 Kontext Max",
    "Juggernaut Pro Flux IMG",
    "Juggernaut Pro Flux TXT",
    "Seedream 3.0",
    "Ideogram Character",
    "Flux1 Kontext Pro",
    "Seedream 4.0",
];

/// When a model was first listed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Seen {
    /// Unix ms: a real time, or the synthetic start-order time of the initial batch.
    pub first_seen: i64,
    /// Part of the first listing of its kind this library saw: never new.
    pub initial: bool,
}

impl Seen {
    /// The start-order guess for a model this library has no record of (an initial one).
    pub fn assumed(title: &str) -> Self {
        Seen { first_seen: start_order_time(title), initial: true }
    }

    /// Whether the model counts as new at `now` (Unix ms): first seen in a later listing, within
    /// the last [`NEW_FOR_MS`].
    pub fn is_new(&self, now: i64) -> bool {
        !self.initial && (0..NEW_FOR_MS).contains(&(now - self.first_seen))
    }

    /// Whole days the model still counts as new (0 when it does not).
    pub fn days_left(&self, now: i64) -> i64 {
        if self.is_new(now) { (self.first_seen + NEW_FOR_MS - now + DAY_MS - 1) / DAY_MS } else { 0 }
    }
}

/// One model of a listing.
#[derive(Clone, Copy, Debug)]
pub struct Listed<'a> {
    pub id: &'a RemoteId,
    pub title: &'a str,
    pub kind: ModelKind,
}

/// A title reduced to lowercase letters and digits, so "Flux.2 [Pro]" finds "flux.2 [pro]".
fn key(title: &str) -> String {
    title.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The place of `title` in the merged start order (0 = newest), if it is in it. The two lists
/// are merged by relative position: the site does not say how a classic and a premium model
/// compare, so the third of one list sits beside the third of the other.
fn start_rank(title: &str) -> Option<usize> {
    let wanted = key(title);
    let lists = [START_ORDER_PREMIUM, START_ORDER_GENERAL];
    let mut places: Vec<(usize, usize, usize, &str)> = lists
        .iter()
        .enumerate()
        .flat_map(|(list, titles)| titles.iter().enumerate().map(move |(place, title)| (place, titles.len(), list, *title)))
        .collect();
    // place / len, compared without division: a/b < c/d  ⇔  a·d < c·b.
    places.sort_by(|a, b| (a.0 * b.1).cmp(&(b.0 * a.1)).then(a.2.cmp(&b.2)));
    places.iter().position(|(_, _, _, title)| key(title) == wanted)
}

/// The synthetic first-seen time of an initial model: [`START_ORDER_AT`] for the newest of the
/// start order, a step earlier for each place below it, and older still for models not in it.
pub fn start_order_time(title: &str) -> i64 {
    let total = START_ORDER_GENERAL.len() + START_ORDER_PREMIUM.len();
    let rank = start_rank(title).unwrap_or(total + 1);
    START_ORDER_AT - i64::try_from(rank).unwrap_or(i64::MAX / START_STEP_MS) * START_STEP_MS
}

/// What to record for a fresh `listing`, given the ids the library knows already: nothing for
/// known models; for a kind none of whose listed models is known, every model as initial (with
/// its start-order time); otherwise each unknown model as first seen `now`.
pub fn record(listing: &[Listed<'_>], known: &HashSet<RemoteId>, now: i64) -> Vec<(RemoteId, Seen)> {
    let fresh_kind = |kind: ModelKind| !listing.iter().any(|model| model.kind == kind && known.contains(model.id));
    let mut out: Vec<(RemoteId, Seen)> = Vec::new();
    for model in listing.iter().filter(|model| !known.contains(model.id)) {
        if out.iter().any(|(id, _)| id == model.id) {
            continue;
        }
        let seen = if fresh_kind(model.kind) { Seen::assumed(model.title) } else { Seen { first_seen: now, initial: false } };
        out.push((model.id.clone(), seen));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed<'a>(models: &'a [(RemoteId, &'a str, ModelKind)]) -> Vec<Listed<'a>> {
        models.iter().map(|(id, title, kind)| Listed { id, title, kind: *kind }).collect()
    }

    #[test]
    fn the_first_listing_follows_the_start_order_and_nothing_in_it_is_new() {
        let now = START_ORDER_AT + 30 * DAY_MS;
        let models = [
            (RemoteId::from("a"), "Supermachine General", ModelKind::Classic),
            (RemoteId::from("b"), "Supermachine Vega", ModelKind::Classic),
            (RemoteId::from("c"), "Some model the site did not list", ModelKind::Classic),
            (RemoteId::from("d"), "qwen image 3.0 PRO", ModelKind::GemImage),
        ];
        let records = record(&listed(&models), &HashSet::new(), now);
        assert_eq!(records.len(), models.len(), "every model is recorded");
        assert!(records.iter().all(|(_, seen)| seen.initial && !seen.is_new(now) && !seen.is_new(seen.first_seen)));
        let time = |id: &str| records.iter().find(|(record, _)| record.as_str() == id).map(|(_, seen)| seen.first_seen).unwrap_or_default();
        assert!(time("b") > time("a"), "Vega is newer than General on the site");
        assert!(time("a") > time("c"), "a model the site did not list is older than every listed one");
        assert!(time("d") >= time("b"), "the newest premium model sits at the top, whatever its spelling");
        assert!(records.iter().all(|(_, seen)| seen.first_seen <= START_ORDER_AT));
    }

    #[test]
    fn a_model_in_a_later_listing_is_new_for_fourteen_days() {
        let now = START_ORDER_AT + 100 * DAY_MS;
        let models = [(RemoteId::from("old"), "Flux", ModelKind::Classic), (RemoteId::from("fresh"), "Brand new", ModelKind::Classic)];
        let known = HashSet::from([RemoteId::from("old")]);
        let records = record(&listed(&models), &known, now);
        assert_eq!(records.len(), 1, "only the unknown model is recorded");
        let (id, seen) = &records[0];
        assert_eq!(id.as_str(), "fresh");
        assert!(!seen.initial && seen.first_seen == now);
        assert!(seen.is_new(now) && seen.is_new(now + NEW_FOR_MS - 1));
        assert!(!seen.is_new(now + NEW_FOR_MS), "new ends after fourteen days");
        assert_eq!(seen.days_left(now), 14);
        assert_eq!(seen.days_left(now + NEW_FOR_MS - DAY_MS), 1);
        assert!(seen.first_seen > Seen::assumed("Supermachine Vega Text").first_seen, "a new model sorts above the start order");
    }

    #[test]
    fn a_kind_listed_for_the_first_time_later_is_an_initial_batch_too() {
        // The video listing failed on the first refresh: its models arrive later, but are not new.
        let now = START_ORDER_AT + 3 * DAY_MS;
        let models = [(RemoteId::from("c1"), "Flux", ModelKind::Classic), (RemoteId::from("v1"), "Some video model", ModelKind::Video)];
        let known = HashSet::from([RemoteId::from("c1")]);
        let records = record(&listed(&models), &known, now);
        assert_eq!(records.len(), 1);
        assert!(records[0].1.initial && !records[0].1.is_new(now));
    }

    #[test]
    fn every_start_order_title_has_its_own_place() {
        let titles: Vec<&str> = START_ORDER_GENERAL.iter().chain(START_ORDER_PREMIUM).copied().collect();
        let keys: HashSet<String> = titles.iter().map(|title| key(title)).collect();
        assert_eq!(keys.len(), titles.len(), "two titles reduce to the same key");
        let times: HashSet<i64> = titles.iter().map(|title| start_order_time(title)).collect();
        assert_eq!(times.len(), titles.len(), "two titles share a time");
        let general: Vec<i64> = START_ORDER_GENERAL.iter().map(|title| start_order_time(title)).collect();
        assert!(general.windows(2).all(|pair| pair[0] > pair[1]), "each list keeps its own order");
    }
}
