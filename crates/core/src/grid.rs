//! X/Y comparison grids: one setting varies along each axis, everything else stays the same
//! (including the seed), so the pictures differ only by what is compared.

use serde::{Deserialize, Serialize};

use crate::draft::{Draft, StyleChoice};
use crate::ids::RemoteId;

/// The most cells one grid may have.
pub const MAX_CELLS: usize = 64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AxisKind {
    /// Values are model ids.
    #[default]
    Model,
    Seed,
    Guidance,
    Steps,
    /// Values are "WIDTHxHEIGHT".
    Size,
    Sampler,
    /// Values are LoRA slugs; "none" for no style.
    Style,
    /// The first value is searched for in the prompt; every value replaces it in turn.
    PromptReplace,
    /// Each value is a whole prompt.
    Prompt,
}

impl AxisKind {
    pub const ALL: [AxisKind; 9] = [
        AxisKind::Model,
        AxisKind::Seed,
        AxisKind::Guidance,
        AxisKind::Steps,
        AxisKind::Size,
        AxisKind::Sampler,
        AxisKind::Style,
        AxisKind::PromptReplace,
        AxisKind::Prompt,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AxisKind::Model => "Model",
            AxisKind::Seed => "Seed",
            AxisKind::Guidance => "Guidance",
            AxisKind::Steps => "Steps",
            AxisKind::Size => "Size",
            AxisKind::Sampler => "Sampler",
            AxisKind::Style => "LoRA style",
            AxisKind::PromptReplace => "Prompt search & replace",
            AxisKind::Prompt => "Prompt",
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            AxisKind::Model => "One column or row per model. Sizes are adapted to what each model offers.",
            AxisKind::Seed => "Whole numbers. Different seeds show how much the result varies by chance.",
            AxisKind::Guidance => "How strictly the model follows the prompt (CFG), e.g. 5, 7, 9, 12.",
            AxisKind::Steps => "Denoising steps, e.g. 20, 30, 40. More is slower and not always better.",
            AxisKind::Size => "Sizes as WIDTHxHEIGHT, e.g. 512x512, 768x1024.",
            AxisKind::Sampler => "Sampler names, e.g. Restart, Euler a.",
            AxisKind::Style => "LoRA slugs; \"none\" compares against no style.",
            AxisKind::PromptReplace => "The first value is a word in your prompt; each value replaces it. Example: red, blue, green.",
            AxisKind::Prompt => "Each value is a complete prompt.",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Axis {
    pub kind: AxisKind,
    pub values: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GridPlan {
    pub x: Option<Axis>,
    pub y: Option<Axis>,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum GridError {
    #[error("Choose what the columns compare and give at least one value.")]
    NoAxis,
    #[error("\"{value}\" is not a valid {axis} value.")]
    BadValue { axis: &'static str, value: String },
    #[error("The grid has {0} cells; at most {MAX_CELLS} are allowed.")]
    TooLarge(usize),
    #[error("\"{0}\" does not occur in the prompt, so replacing it changes nothing.")]
    NotInPrompt(String),
}

/// One picture of the grid: its place and the form that makes it.
#[derive(Clone, Debug, PartialEq)]
pub struct GridCell {
    pub x: usize,
    pub y: usize,
    pub x_label: String,
    pub y_label: String,
    pub draft: Draft,
    /// The prompt to send (after a search & replace).
    pub prompt: String,
}

impl GridPlan {
    pub fn cell_count(&self) -> usize {
        let len = |axis: &Option<Axis>| axis.as_ref().map_or(1, |axis| axis.values.iter().filter(|value| !value.trim().is_empty()).count().max(1));
        len(&self.x) * len(&self.y)
    }

    /// The cells, row by row. The base form's seed is used for every cell (unless seeds are an
    /// axis); pass the seed to use when the form has none.
    pub fn cells(&self, base: &Draft, seed: u64) -> Result<Vec<GridCell>, GridError> {
        let x = self.x.as_ref().filter(|axis| axis.values.iter().any(|value| !value.trim().is_empty())).ok_or(GridError::NoAxis)?;
        let count = self.cell_count();
        if count > MAX_CELLS {
            return Err(GridError::TooLarge(count));
        }
        let values =
            |axis: &Axis| -> Vec<String> { axis.values.iter().map(|value| value.trim().to_owned()).filter(|value| !value.is_empty()).collect() };
        let x_values = values(x);
        let y_values = self.y.as_ref().map(values).filter(|values| !values.is_empty());
        let mut base = base.clone();
        base.seed = Some(base.seed.unwrap_or(seed));
        let mut cells = Vec::with_capacity(count);
        for (row, y_value) in y_values.as_ref().map_or(vec![None], |values| values.iter().map(Some).collect()).into_iter().enumerate() {
            for (column, x_value) in x_values.iter().enumerate() {
                let mut draft = base.clone();
                let mut prompt = base.prompt.clone();
                apply(x, column, x_value, &x_values, &mut draft, &mut prompt)?;
                if let (Some(y), Some(y_value), Some(y_values)) = (&self.y, y_value, &y_values) {
                    apply(y, row, y_value, y_values, &mut draft, &mut prompt)?;
                }
                cells.push(GridCell { x: column, y: row, x_label: x_value.clone(), y_label: y_value.cloned().unwrap_or_default(), draft, prompt });
            }
        }
        Ok(cells)
    }
}

fn apply(axis: &Axis, index: usize, value: &str, all: &[String], draft: &mut Draft, prompt: &mut String) -> Result<(), GridError> {
    let bad = || GridError::BadValue { axis: axis.kind.label(), value: value.to_owned() };
    match axis.kind {
        AxisKind::Model => draft.model_id = Some(RemoteId::from(value)),
        AxisKind::Seed => draft.seed = Some(value.parse().map_err(|_| bad())?),
        AxisKind::Guidance => {
            draft.guidance = Some(value.parse().ok().filter(|guidance: &f64| guidance.is_finite() && *guidance > 0.0).ok_or_else(bad)?)
        }
        AxisKind::Steps => draft.steps = Some(value.parse().ok().filter(|steps| *steps > 0).ok_or_else(bad)?),
        AxisKind::Size => {
            let (width, height) = parse_size(value).ok_or_else(bad)?;
            draft.width = width;
            draft.height = height;
        }
        AxisKind::Sampler => draft.sampler = Some(value.to_owned()),
        AxisKind::Style => {
            draft.style = if value.eq_ignore_ascii_case("none") {
                None
            } else {
                Some(StyleChoice { slug: value.to_owned(), name: value.to_owned(), trigger_words: Vec::new(), add_trigger_words: false })
            }
        }
        AxisKind::PromptReplace => {
            let search = all.first().map(String::as_str).unwrap_or_default();
            if !prompt.contains(search) {
                return Err(GridError::NotInPrompt(search.to_owned()));
            }
            if index > 0 {
                *prompt = prompt.replace(search, value);
            }
        }
        AxisKind::Prompt => *prompt = value.to_owned(),
    }
    Ok(())
}

/// "768x1024" (also with × or spaces) as (768, 1024).
pub fn parse_size(text: &str) -> Option<(u32, u32)> {
    let normalized = text.to_lowercase().replace('×', "x").replace(' ', "");
    let (width, height) = normalized.split_once('x')?;
    let (width, height) = (width.parse().ok()?, height.parse().ok()?);
    (width > 0 && height > 0 && width <= 16384 && height <= 16384).then_some((width, height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_two_axis_grid_has_one_cell_per_pair_with_the_shared_seed() {
        let plan = GridPlan {
            x: Some(Axis { kind: AxisKind::Guidance, values: vec!["5".into(), "9".into(), " ".into()] }),
            y: Some(Axis { kind: AxisKind::PromptReplace, values: vec!["red".into(), "blue".into()] }),
        };
        let base = Draft { prompt: "a red car".into(), ..Default::default() };
        let cells = plan.cells(&base, 99).unwrap();
        assert_eq!(cells.len(), 4);
        assert!(cells.iter().all(|cell| cell.draft.seed == Some(99)));
        let last = cells.last().unwrap();
        assert_eq!((last.x, last.y, last.prompt.as_str(), last.draft.guidance), (1, 1, "a blue car", Some(9.0)));
    }

    #[test]
    fn bad_values_and_oversized_grids_are_refused() {
        let plan = GridPlan { x: Some(Axis { kind: AxisKind::Steps, values: vec!["many".into()] }), y: None };
        assert!(matches!(plan.cells(&Draft::default(), 1), Err(GridError::BadValue { .. })));
        let many: Vec<String> = (0..9).map(|n| n.to_string()).collect();
        let plan = GridPlan { x: Some(Axis { kind: AxisKind::Seed, values: many.clone() }), y: Some(Axis { kind: AxisKind::Seed, values: many }) };
        assert_eq!(plan.cells(&Draft::default(), 1), Err(GridError::TooLarge(81)));
        assert_eq!(GridPlan::default().cells(&Draft::default(), 1), Err(GridError::NoAxis));
    }

    #[test]
    fn sizes_parse_in_the_forms_people_write() {
        assert_eq!(parse_size("768x1024"), Some((768, 1024)));
        assert_eq!(parse_size("1024 × 768"), Some((1024, 768)));
        assert_eq!(parse_size("0x5"), None);
        assert_eq!(parse_size("big"), None);
    }
}
