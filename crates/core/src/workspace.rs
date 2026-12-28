//! The workspace: the undoable "document" of the app. It holds the Create form, presets, the
//! snippet library and wildcard lists, and is saved as a versioned JSON envelope.

use serde::{Deserialize, Serialize};

use crate::draft::Draft;
use crate::wildcards::WildcardList;

/// The `format` field of a saved workspace.
pub const FORMAT: &str = "superimage-workspace";
/// The newest file version this build writes and reads.
pub const FORMAT_VERSION: u32 = 1;
/// Upper bound on a workspace file. Files are untrusted input: refuse before allocating.
pub const MAX_FILE_BYTES: usize = 32 * 1024 * 1024;
/// Upper bounds on list lengths.
pub const MAX_PRESETS: usize = 1000;
pub const MAX_SNIPPETS: usize = 5000;
pub const MAX_WILDCARD_LISTS: usize = 500;

/// Which parts of the form a preset sets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PresetScope {
    /// Model, prompt and every setting.
    #[default]
    Everything,
    /// Model and settings, keeping the current prompt.
    Settings,
    /// Prompt and negative prompt only.
    Prompt,
}

impl PresetScope {
    pub fn label(self) -> &'static str {
        match self {
            PresetScope::Everything => "Everything",
            PresetScope::Settings => "Settings, not the prompt",
            PresetScope::Prompt => "Prompt only",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Preset {
    pub id: u64,
    pub name: String,
    pub scope: PresetScope,
    pub draft: Draft,
    /// Shown with the preset ("for product shots on white").
    pub description: String,
}

impl Default for Preset {
    fn default() -> Self {
        Self { id: 0, name: String::new(), scope: PresetScope::Everything, draft: Draft::default(), description: String::new() }
    }
}

impl Preset {
    /// The form after applying this preset to `current`.
    pub fn apply_to(&self, current: &Draft) -> Draft {
        // A preset is a fresh start: it is nobody's remix (`remix_of` stays only with the
        // current settings).
        match self.scope {
            PresetScope::Everything => Draft { remix_of: None, ..self.draft.clone() },
            PresetScope::Settings => {
                Draft { prompt: current.prompt.clone(), negative_prompt: current.negative_prompt.clone(), remix_of: None, ..self.draft.clone() }
            }
            PresetScope::Prompt => {
                Draft { prompt: self.draft.prompt.clone(), negative_prompt: self.draft.negative_prompt.clone(), ..current.clone() }
            }
        }
    }
}

/// A reusable piece of prompt text.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Snippet {
    pub id: u64,
    pub category: String,
    pub name: String,
    pub text: String,
    /// Inserted into the negative prompt instead.
    pub negative: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Workspace {
    pub draft: Draft,
    pub presets: Vec<Preset>,
    pub snippets: Vec<Snippet>,
    pub wildcards: Vec<WildcardList>,
    next_id: u64,
}

impl Default for Workspace {
    fn default() -> Self {
        let mut workspace = Self { draft: Draft::default(), presets: Vec::new(), snippets: Vec::new(), wildcards: Vec::new(), next_id: 1 };
        for (category, name, text, negative) in STARTER_SNIPPETS {
            let id = workspace.next_id();
            workspace.snippets.push(Snippet { id, category: (*category).into(), name: (*name).into(), text: (*text).into(), negative: *negative });
        }
        workspace.wildcards = vec![
            WildcardList {
                name: "color".into(),
                values: ["red", "teal", "golden", "violet", "emerald", "crimson", "ivory"].map(String::from).to_vec(),
            },
            WildcardList {
                name: "lighting".into(),
                values: ["golden hour", "soft window light", "neon glow", "overcast daylight", "dramatic rim light", "candlelight"]
                    .map(String::from)
                    .to_vec(),
            },
            WildcardList {
                name: "medium".into(),
                values: ["oil painting", "watercolor", "35mm photograph", "3d render", "ink drawing", "gouache illustration"]
                    .map(String::from)
                    .to_vec(),
            },
        ];
        workspace
    }
}

/// A small starter library so the snippet panel is useful on day one. Users edit or delete it.
const STARTER_SNIPPETS: &[(&str, &str, &str, bool)] = &[
    ("Lighting", "Golden hour", "golden hour, warm low sun, long soft shadows", false),
    ("Lighting", "Studio softbox", "studio lighting, large softbox, even soft light", false),
    ("Lighting", "Rim light", "dramatic rim light, dark background", false),
    ("Lighting", "Neon night", "neon lights, wet streets, reflections, night", false),
    ("Camera", "Portrait 85mm", "85mm lens, f/1.8, shallow depth of field, bokeh", false),
    ("Camera", "Wide angle", "24mm wide angle, deep focus", false),
    ("Camera", "Macro", "macro photography, extreme close-up, fine detail", false),
    ("Camera", "Aerial", "aerial view, drone shot, from above", false),
    ("Style", "Cinematic", "cinematic still, film grain, color graded", false),
    ("Style", "Watercolor", "loose watercolor painting, paper texture, soft washes", false),
    ("Style", "Studio Ghibli-like", "hand-painted anime background, lush, whimsical", false),
    ("Style", "Product shot", "commercial product photography, clean white background, soft shadow", false),
    ("Style", "Isometric", "isometric 3d illustration, clean shapes, soft colors", false),
    ("Quality", "Highly detailed", "highly detailed, sharp focus, intricate", false),
    ("Negative", "General", "blurry, low quality, jpeg artifacts, watermark, text, signature, deformed", true),
    ("Negative", "Anatomy", "extra fingers, extra limbs, malformed hands, bad anatomy, distorted face", true),
    ("Negative", "Clean image", "frame, border, logo, caption, cropped", true),
];

#[derive(Debug, thiserror::Error)]
pub enum FormatError {
    #[error("the file is larger than {MAX_FILE_BYTES} bytes")]
    TooLarge,
    #[error("the file is not a SuperImage Studio workspace")]
    WrongFormat,
    #[error("the file was written by a newer version (file version {0}, this build reads up to {FORMAT_VERSION})")]
    Newer(u32),
    #[error("the workspace has too many entries")]
    TooManyEntries,
    #[error("the file is damaged: {0}")]
    Damaged(String),
}

#[derive(Serialize, Deserialize)]
struct Envelope {
    format: String,
    version: u32,
    #[serde(default)]
    saved_by: String,
    workspace: serde_json::Value,
}

impl Workspace {
    /// A fresh id for a preset or snippet.
    pub fn next_id(&mut self) -> u64 {
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        id
    }

    pub fn preset(&self, id: u64) -> Option<&Preset> {
        self.presets.iter().find(|preset| preset.id == id)
    }

    pub fn snippet(&self, id: u64) -> Option<&Snippet> {
        self.snippets.iter().find(|snippet| snippet.id == id)
    }

    /// Takes over what another program changed in the file: `theirs` against `base`, the file as
    /// both knew it. What was changed here stays; the form comes along only `with_draft`, and
    /// only if it is untouched here.
    pub fn adopt(&mut self, base: &Workspace, theirs: &Workspace, with_draft: bool) {
        self.next_id = self.next_id.max(theirs.next_id);
        if with_draft && self.draft == base.draft {
            self.draft = theirs.draft.clone();
        }
        let mut next_id = self.next_id;
        let mut fresh = || {
            next_id += 1;
            next_id - 1
        };
        adopt_list(&mut self.presets, &base.presets, &theirs.presets, |preset| preset.id, |preset| preset.id = fresh());
        adopt_list(&mut self.snippets, &base.snippets, &theirs.snippets, |snippet| snippet.id, |snippet| snippet.id = fresh());
        self.next_id = next_id;
        // Lists go by name: two of one name would be the same to every prompt, so mine stays.
        adopt_list(&mut self.wildcards, &base.wildcards, &theirs.wildcards, |list| list.name.to_lowercase(), |list| list.name.clear());
        self.wildcards.retain(|list| !list.name.is_empty());
    }

    /// Snippet categories in first-seen order.
    pub fn snippet_categories(&self) -> Vec<String> {
        let mut categories: Vec<String> = Vec::new();
        for snippet in &self.snippets {
            if !categories.contains(&snippet.category) {
                categories.push(snippet.category.clone());
            }
        }
        categories
    }

    /// The workspace as file bytes.
    pub fn write(&self, saved_by: &str) -> Result<Vec<u8>, FormatError> {
        let workspace = serde_json::to_value(self).map_err(|error| FormatError::Damaged(error.to_string()))?;
        let envelope = Envelope { format: FORMAT.to_owned(), version: FORMAT_VERSION, saved_by: saved_by.to_owned(), workspace };
        serde_json::to_vec_pretty(&envelope).map_err(|error| FormatError::Damaged(error.to_string()))
    }

    /// Reads file bytes. Every limit is checked before the data is trusted.
    pub fn read(bytes: &[u8]) -> Result<Workspace, FormatError> {
        if bytes.len() > MAX_FILE_BYTES {
            return Err(FormatError::TooLarge);
        }
        let envelope: Envelope = serde_json::from_slice(bytes).map_err(|_| FormatError::WrongFormat)?;
        if envelope.format != FORMAT {
            return Err(FormatError::WrongFormat);
        }
        if envelope.version > FORMAT_VERSION {
            return Err(FormatError::Newer(envelope.version));
        }
        let mut workspace: Workspace = serde_json::from_value(envelope.workspace).map_err(|error| FormatError::Damaged(error.to_string()))?;
        if workspace.presets.len() > MAX_PRESETS || workspace.snippets.len() > MAX_SNIPPETS || workspace.wildcards.len() > MAX_WILDCARD_LISTS {
            return Err(FormatError::TooManyEntries);
        }
        // Ids handed out after loading must not collide with the ones in the file.
        let highest = workspace.presets.iter().map(|preset| preset.id).chain(workspace.snippets.iter().map(|snippet| snippet.id)).max().unwrap_or(0);
        workspace.next_id = workspace.next_id.max(highest.saturating_add(1));
        workspace.draft.count = workspace.draft.count.clamp(1, crate::request::MAX_COUNT);
        Ok(workspace)
    }
}

/// Brings `mine` in line with what `theirs` changed against `base`: items added, removed and
/// changed there, unless the same item was changed here. An item added on both sides under one
/// key gets another one from `rekey`.
fn adopt_list<T: Clone + PartialEq, K: PartialEq>(mine: &mut Vec<T>, base: &[T], theirs: &[T], key: impl Fn(&T) -> K, mut rekey: impl FnMut(&mut T)) {
    let find = |list: &[T], wanted: &K| list.iter().find(|item| key(item) == *wanted).cloned();
    mine.retain(|item| {
        let id = key(item);
        // Gone there: gone here too, unless it was changed here.
        find(theirs, &id).is_some() || find(base, &id).as_ref() != Some(item)
    });
    for item in theirs {
        let id = key(item);
        let before = find(base, &id);
        if before.as_ref() == Some(item) {
            continue;
        }
        match mine.iter_mut().find(|known| key(known) == id) {
            Some(known) if Some(&*known) == before.as_ref() => *known = item.clone(),
            Some(known) if known == item => {}
            // Changed on both sides: what was done here stays.
            Some(_) if before.is_some() => {}
            Some(_) => {
                let mut item = item.clone();
                rekey(&mut item);
                mine.push(item);
            }
            // Removed here, changed there.
            None if before.is_some() => {}
            None => mine.push(item.clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draft::ComposeMode;

    #[test]
    fn a_saved_workspace_reads_back_equal() {
        let mut workspace = Workspace::default();
        workspace.draft.prompt = "a fox".into();
        workspace.draft.mode = ComposeMode::Grid;
        let id = workspace.next_id();
        workspace.presets.push(Preset { id, name: "Mine".into(), ..Default::default() });
        let bytes = workspace.write("test").unwrap();
        assert_eq!(Workspace::read(&bytes).unwrap(), workspace);
    }

    #[test]
    fn hostile_files_are_refused_or_repaired_without_panicking() {
        for bytes in [&b""[..], b"{", b"[]", b"{\"format\":\"other\",\"version\":1,\"workspace\":{}}", b"\xff\xfe\x00"] {
            assert!(Workspace::read(bytes).is_err());
        }
        let newer = format!("{{\"format\":\"{FORMAT}\",\"version\":{},\"workspace\":{{}}}}", FORMAT_VERSION + 1);
        assert!(matches!(Workspace::read(newer.as_bytes()), Err(FormatError::Newer(_))));
        let stale = format!(
            "{{\"format\":\"{FORMAT}\",\"version\":1,\"workspace\":{{\"presets\":[{{\"id\":9}}],\"next_id\":1,\"draft\":{{\"count\":99}}}}}}"
        );
        let mut workspace = Workspace::read(stale.as_bytes()).unwrap();
        assert_ne!(workspace.next_id(), 9);
        assert_eq!(workspace.draft.count, 4);
    }

    #[test]
    fn a_settings_preset_keeps_the_prompt_and_a_prompt_preset_keeps_the_settings() {
        let current = Draft { prompt: "mine".into(), width: 512, height: 512, ..Default::default() };
        let stored = Draft { prompt: "theirs".into(), width: 768, height: 1024, ..Default::default() };
        let settings = Preset { scope: PresetScope::Settings, draft: stored.clone(), ..Default::default() }.apply_to(&current);
        assert_eq!((settings.prompt.as_str(), settings.width), ("mine", 768));
        let prompt = Preset { scope: PresetScope::Prompt, draft: stored, ..Default::default() }.apply_to(&current);
        assert_eq!((prompt.prompt.as_str(), prompt.width), ("theirs", 512));
    }

    #[test]
    fn what_two_programs_added_to_the_lists_is_all_there() {
        let snippet = |workspace: &mut Workspace, name: &str| {
            let id = workspace.next_id();
            workspace.snippets.push(Snippet { id, name: name.into(), ..Snippet::default() });
            id
        };
        let names = |workspace: &Workspace| workspace.snippets.iter().map(|snippet| snippet.name.clone()).collect::<Vec<_>>();
        let mut base = Workspace { snippets: Vec::new(), ..Workspace::default() };
        let old = snippet(&mut base, "old");
        let gone = snippet(&mut base, "gone");
        let (mut mine, mut theirs) = (base.clone(), base.clone());
        snippet(&mut mine, "mine");
        snippet(&mut theirs, "theirs");
        mine.snippets.retain(|snippet| snippet.id != gone);
        theirs.snippets.iter_mut().filter(|snippet| snippet.id == old).for_each(|snippet| snippet.name = "renamed".into());
        mine.draft.prompt = "typed here".into();
        theirs.draft.prompt = "typed there".into();
        mine.adopt(&base, &theirs, true);
        assert_eq!(names(&mine), ["renamed", "mine", "theirs"]);
        let ids: std::collections::BTreeSet<u64> = mine.snippets.iter().map(|snippet| snippet.id).collect();
        assert_eq!(ids.len(), 3, "both had the same next id");
        assert!(mine.snippets.iter().all(|snippet| snippet.id < mine.next_id), "the next id is free");
        assert_eq!(mine.draft.prompt, "typed here", "the form of the window in use stays");
        let mut idle = base.clone();
        idle.adopt(&base, &theirs, true);
        assert_eq!((idle.draft.prompt.as_str(), names(&idle)), ("typed there", names(&theirs)));
    }
}
