//! Prompt variation syntax.
//!
//! - `{red|green|blue}`: one of the alternatives. `\{` and `\|` stay literal.
//! - `__animals__`: one line of the named wildcard list.
//!
//! "Matrix" expands every combination (capped); "random" draws N prompts with a seeded generator
//! so the same seed gives the same prompts.

use serde::{Deserialize, Serialize};

/// The most prompts one expansion may produce.
pub const MAX_EXPANSION: usize = 1000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WildcardList {
    pub name: String,
    pub values: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WildcardError {
    #[error("there is no wildcard list named \"{0}\"")]
    UnknownList(String),
    #[error("the wildcard list \"{0}\" is empty")]
    EmptyList(String),
    #[error("a \"{{\" has no matching \"}}\"")]
    Unclosed,
    #[error("this prompt has {0} combinations; at most {MAX_EXPANSION} can be generated at once")]
    TooMany(u64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Part {
    Text(String),
    Choice(Vec<String>),
}

/// How a batch turns one prompt into many.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WildcardMode {
    /// Every combination once.
    #[default]
    Matrix,
    /// N prompts, alternatives drawn at random.
    Random,
}

fn parse(text: &str, lists: &[WildcardList]) -> Result<Vec<Part>, WildcardError> {
    let mut parts = Vec::new();
    let mut literal = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some(next) = chars.next() {
                    literal.push(next);
                }
            }
            '{' => {
                let mut options = vec![String::new()];
                let mut closed = false;
                while let Some(c) = chars.next() {
                    match c {
                        '\\' => {
                            if let (Some(next), Some(last)) = (chars.next(), options.last_mut()) {
                                last.push(next);
                            }
                        }
                        '|' => options.push(String::new()),
                        '}' => {
                            closed = true;
                            break;
                        }
                        other => {
                            if let Some(last) = options.last_mut() {
                                last.push(other);
                            }
                        }
                    }
                }
                if !closed {
                    return Err(WildcardError::Unclosed);
                }
                if !literal.is_empty() {
                    parts.push(Part::Text(std::mem::take(&mut literal)));
                }
                parts.push(Part::Choice(options));
            }
            '_' if chars.peek() == Some(&'_') => {
                chars.next();
                // `__name__`: read up to the closing double underscore.
                let rest: String = chars.clone().collect();
                match rest.find("__") {
                    Some(end) if end > 0 && rest[..end].chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_' || c == ' ') => {
                        let name = rest[..end].trim().to_owned();
                        // `end` counts bytes; "köpfe" has more of them than letters.
                        for _ in 0..rest[..end].chars().count() + 2 {
                            chars.next();
                        }
                        let list = lists
                            .iter()
                            .find(|list| list.name.eq_ignore_ascii_case(&name))
                            .ok_or_else(|| WildcardError::UnknownList(name.clone()))?;
                        let values: Vec<String> = list.values.iter().map(|value| value.trim().to_owned()).filter(|value| !value.is_empty()).collect();
                        if values.is_empty() {
                            return Err(WildcardError::EmptyList(name));
                        }
                        if !literal.is_empty() {
                            parts.push(Part::Text(std::mem::take(&mut literal)));
                        }
                        parts.push(Part::Choice(values));
                    }
                    _ => literal.push_str("__"),
                }
            }
            other => literal.push(other),
        }
    }
    if !literal.is_empty() {
        parts.push(Part::Text(literal));
    }
    Ok(parts)
}

/// Whether the text uses any variation syntax.
pub fn has_variations(text: &str) -> bool {
    text.contains('{') || text.contains("__")
}

/// How many distinct prompts the text stands for (saturating).
pub fn combinations(text: &str, lists: &[WildcardList]) -> Result<u64, WildcardError> {
    Ok(parse(text, lists)?.iter().fold(1u64, |total, part| match part {
        Part::Text(_) => total,
        Part::Choice(options) => total.saturating_mul(options.len() as u64),
    }))
}

/// Every combination, in order (the first alternative varies slowest).
pub fn expand_all(text: &str, lists: &[WildcardList]) -> Result<Vec<String>, WildcardError> {
    let parts = parse(text, lists)?;
    let total = combinations(text, lists)?;
    if total > MAX_EXPANSION as u64 {
        return Err(WildcardError::TooMany(total));
    }
    let mut prompts = vec![String::new()];
    for part in &parts {
        match part {
            Part::Text(text) => prompts.iter_mut().for_each(|prompt| prompt.push_str(text)),
            Part::Choice(options) => {
                prompts = prompts.iter().flat_map(|prompt| options.iter().map(move |option| format!("{prompt}{option}"))).collect();
            }
        }
    }
    Ok(prompts.into_iter().map(|prompt| tidy(&prompt)).collect())
}

/// `count` prompts with alternatives drawn by a generator seeded with `seed`.
pub fn expand_random(text: &str, lists: &[WildcardList], count: usize, seed: u64) -> Result<Vec<String>, WildcardError> {
    let parts = parse(text, lists)?;
    let mut rng = SplitMix64(seed);
    Ok((0..count.min(MAX_EXPANSION))
        .map(|_| {
            let mut prompt = String::new();
            for part in &parts {
                match part {
                    Part::Text(text) => prompt.push_str(text),
                    Part::Choice(options) => {
                        let index = (rng.next_u64() % options.len().max(1) as u64) as usize;
                        if let Some(option) = options.get(index) {
                            prompt.push_str(option);
                        }
                    }
                }
            }
            tidy(&prompt)
        })
        .collect())
}

/// Collapses the doubled spaces and stray commas an empty alternative leaves behind.
fn tidy(prompt: &str) -> String {
    let mut out = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
    while out.contains(", ,") {
        out = out.replace(", ,", ",");
    }
    out.trim_matches(|c: char| c == ',' || c.is_whitespace()).to_owned()
}

/// A small, fast, seedable generator; enough to vary prompts and pick seeds.
#[derive(Clone, Copy, Debug)]
pub struct SplitMix64(pub u64);

impl SplitMix64 {
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A seed the API accepts (it uses 32-bit seeds).
    pub fn next_seed(&mut self) -> u64 {
        self.next_u64() % 4_294_967_295
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lists() -> Vec<WildcardList> {
        vec![WildcardList { name: "animal".into(), values: vec!["fox".into(), " ".into(), "owl".into()] }]
    }

    #[test]
    fn a_matrix_covers_every_combination_once() {
        let prompts = expand_all("a {red|blue} __animal__ at {dawn|dusk|night}", &lists()).unwrap();
        assert_eq!(prompts.len(), 2 * 2 * 3);
        let unique: std::collections::BTreeSet<_> = prompts.iter().collect();
        assert_eq!(unique.len(), prompts.len());
        assert!(prompts.contains(&"a blue owl at night".to_owned()));
    }

    #[test]
    fn random_expansion_repeats_for_the_same_seed_and_varies_across_seeds() {
        let text = "{a|b|c|d|e|f|g|h} {1|2|3|4|5|6|7|8}";
        let first = expand_random(text, &[], 6, 42).unwrap();
        assert_eq!(first, expand_random(text, &[], 6, 42).unwrap());
        assert_ne!(first, expand_random(text, &[], 6, 43).unwrap());
    }

    #[test]
    fn mistakes_are_reported_not_panicked_on() {
        assert_eq!(expand_all("a {b|c", &[]), Err(WildcardError::Unclosed));
        assert_eq!(expand_all("__missing__", &[]), Err(WildcardError::UnknownList("missing".into())));
        let huge = "{a|b|c|d|e|f|g|h|i|j}".repeat(4);
        assert!(matches!(expand_all(&huge, &[]), Err(WildcardError::TooMany(10_000))));
        // A list name with umlauts takes nothing of the text after it.
        let heads = [WildcardList { name: "köpfe".into(), values: vec!["fox".into()] }];
        assert_eq!(expand_all("a __köpfe__ in snow", &heads).unwrap(), vec!["a fox in snow".to_owned()]);
        // Escapes and lone underscores stay literal.
        assert_eq!(expand_all(r"snake\_case \{x\} a__b", &[]).unwrap(), vec!["snake_case {x} a__b".to_owned()]);
    }

    #[test]
    fn empty_alternatives_leave_no_stray_punctuation() {
        assert_eq!(
            expand_all("portrait, {|soft light}, 35mm", &[]).unwrap(),
            vec!["portrait, 35mm".to_owned(), "portrait, soft light, 35mm".to_owned()]
        );
    }
}
