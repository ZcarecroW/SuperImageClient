//! What things cost, computed locally from the model catalog (no request needed).

use std::iter::Sum;
use std::ops::{Add, AddAssign, Mul};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::remote::{Model, ModelKind, number, values_match};
use crate::request::ToolKind;

/// An amount of the two currencies.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cost {
    pub credits: f64,
    pub gems: f64,
}

impl Cost {
    pub const ZERO: Cost = Cost { credits: 0.0, gems: 0.0 };

    pub fn credits(credits: f64) -> Self {
        Self { credits, gems: 0.0 }
    }

    pub fn gems(gems: f64) -> Self {
        Self { credits: 0.0, gems }
    }

    pub fn is_zero(&self) -> bool {
        self.credits.abs() < 1e-9 && self.gems.abs() < 1e-9
    }

    /// "3 credits", "120 gems", "3 credits + 120 gems", "free".
    pub fn describe(&self) -> String {
        match (self.credits > 1e-9, self.gems > 1e-9) {
            (true, true) => format!("{} credits + {} gems", amount(self.credits), amount(self.gems)),
            (true, false) => format!("{} {}", amount(self.credits), if (self.credits - 1.0).abs() < 1e-9 { "credit" } else { "credits" }),
            (false, true) => format!("{} gems", amount(self.gems)),
            (false, false) => "free".to_owned(),
        }
    }
}

/// A number as people write prices: no trailing zeros, at most two decimals.
pub fn amount(value: f64) -> String {
    let rounded = (value * 100.0).round() / 100.0;
    if (rounded - rounded.round()).abs() < 1e-9 {
        format!("{}", rounded.round() as i64)
    } else {
        format!("{rounded:.2}").trim_end_matches('0').to_owned()
    }
}

impl Add for Cost {
    type Output = Cost;
    fn add(self, other: Cost) -> Cost {
        Cost { credits: self.credits + other.credits, gems: self.gems + other.gems }
    }
}

impl AddAssign for Cost {
    fn add_assign(&mut self, other: Cost) {
        *self = *self + other;
    }
}

impl Mul<f64> for Cost {
    type Output = Cost;
    fn mul(self, factor: f64) -> Cost {
        Cost { credits: self.credits * factor, gems: self.gems * factor }
    }
}

impl Sum for Cost {
    fn sum<I: Iterator<Item = Cost>>(iter: I) -> Cost {
        iter.fold(Cost::ZERO, Add::add)
    }
}

/// A price, and how sure it is.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Estimate {
    pub cost: Cost,
    /// False when the catalog does not say enough to compute the price exactly.
    pub exact: bool,
    /// Why the price is uncertain, for the "i" hint.
    pub note: Option<String>,
    /// The most gems it can cost, when `cost` is only the least: the model's dearest options.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gems_up_to: Option<f64>,
}

impl Estimate {
    pub fn exact(cost: Cost) -> Self {
        Self { cost, exact: true, note: None, gems_up_to: None }
    }

    /// "3 credits", "≈ 4 credits", "from 16 gems" (the least it costs, when only that is known).
    pub fn describe(&self) -> String {
        match (self.exact, self.open_ended()) {
            (true, _) => self.cost.describe(),
            (false, Some(_)) => format!("from {}", self.cost.describe()),
            (false, None) => format!("≈ {}", self.cost.describe()),
        }
    }

    /// The most gems it can cost, when that is more than `cost` says.
    pub fn open_ended(&self) -> Option<f64> {
        self.gems_up_to.filter(|most| *most > self.cost.gems + 1e-9)
    }

    /// The dearest it can become.
    pub fn at_most(&self) -> Cost {
        Cost { credits: self.cost.credits, gems: self.open_ended().unwrap_or(self.cost.gems) }
    }

    /// This estimate for a part of the job (`factor` of its images): a job split in two.
    pub fn scaled(&self, factor: f64) -> Estimate {
        let factor = if factor.is_finite() { factor.max(0.0) } else { 1.0 };
        Estimate { cost: self.cost * factor, exact: self.exact, note: self.note.clone(), gems_up_to: self.gems_up_to.map(|most| most * factor) }
    }
}

impl Add for Estimate {
    type Output = Estimate;
    fn add(self, other: Estimate) -> Estimate {
        let gems_up_to = (self.gems_up_to.is_some() || other.gems_up_to.is_some()).then(|| self.at_most().gems + other.at_most().gems);
        Estimate { cost: self.cost + other.cost, exact: self.exact && other.exact, note: self.note.or(other.note), gems_up_to }
    }
}

impl Sum for Estimate {
    fn sum<I: Iterator<Item = Estimate>>(iter: I) -> Estimate {
        iter.fold(Estimate::exact(Cost::ZERO), Add::add)
    }
}

/// A classic job: the resolution's credit cost times the number of images.
pub fn classic(model: &Model, width: u32, height: u32, count: u32) -> Estimate {
    match model.resolution(width, height) {
        Some(resolution) => Estimate::exact(Cost::credits(resolution.credit_cost * f64::from(count.max(1)))),
        None => {
            // Unknown size (or a model without a size list): assume the dearest size.
            let dearest = model.config.resolutions.iter().map(|resolution| resolution.credit_cost).fold(0.0, f64::max);
            let each = if dearest > 0.0 { dearest } else { 2.0 };
            Estimate {
                cost: Cost::credits(each * f64::from(count.max(1))),
                exact: false,
                note: Some(format!("{} does not list a price for this size.", model.title)),
                gems_up_to: None,
            }
        }
    }
}

/// A premium or video job: the gem price times the chosen options' multipliers times the number
/// of results. Some models price by duration or report no base price; then the estimate is the
/// model's stated minimum and is marked inexact.
pub fn gem(model: &Model, values: &Map<String, Value>) -> Estimate {
    let Some(schema) = model.schema() else {
        let note = Some("The model has no input schema.".into());
        return Estimate { cost: Cost::gems(model.gem_price.unwrap_or(0.0)), exact: false, note, gems_up_to: None };
    };
    let base = schema.base_cost.filter(|cost| *cost > 0.0).or(model.gem_price).unwrap_or(0.0);
    let mut factor = 1.0;
    let mut results = 1.0;
    let mut priced_by_duration = false;
    for field in &schema.inputs {
        let value = values.get(&field.name).filter(|value| !value.is_null()).unwrap_or(&field.default);
        if let Some(option) = field.option_for(value)
            && let Some(multiplier) = option.gem_multiplier
        {
            factor *= multiplier;
        }
        if let Value::Array(chosen) = value {
            for item in chosen {
                if let Some(multiplier) =
                    field.options.iter().find(|option| values_match(&option.value, item)).and_then(|option| option.gem_multiplier)
                {
                    factor *= multiplier;
                }
            }
        }
        if field.name == "numberResults" {
            results = number(value).unwrap_or(1.0).max(1.0);
        }
        if field.name == "duration" && field.options.is_empty() {
            priced_by_duration = true;
        }
    }
    let computed = base * factor * results;
    let floor = schema.min_cost.unwrap_or(0.0) * results;
    if base <= 0.0 {
        return Estimate {
            cost: Cost::gems(floor),
            exact: false,
            note: Some(
                "Supermachine does not publish a base price for this model; this is its minimum. The final price depends on the options.".into(),
            ),
            gems_up_to: schema.max_cost,
        };
    }
    if priced_by_duration || computed + 1e-9 < floor {
        return Estimate {
            cost: Cost::gems(computed.max(floor)),
            exact: false,
            note: Some("The price depends on the duration; Supermachine charges the exact amount.".into()),
            gems_up_to: schema.max_cost,
        };
    }
    Estimate::exact(Cost::gems(computed))
}

/// A tool call.
pub fn tool(kind: ToolKind) -> Estimate {
    Estimate::exact(Cost::credits(kind.cost()))
}

/// The price of one job for `model` with the given form values (classic: size and count).
pub fn for_model(model: &Model, width: u32, height: u32, count: u32, values: &Map<String, Value>) -> Estimate {
    match model.kind() {
        ModelKind::Classic => classic(model, width, height, count),
        ModelKind::GemImage | ModelKind::Video => gem(model, values),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::{FieldKind, FieldOption, InputSchema, ModelConfig, Resolution, SchemaField};

    fn video() -> Model {
        Model {
            type_name: "video".into(),
            uses_gems: true,
            gem_price: Some(560.0),
            input_schema: Some(InputSchema {
                inputs: vec![
                    SchemaField {
                        name: "dimensions".into(),
                        kind: FieldKind::Dropdown,
                        default: Value::from("1366x768"),
                        options: vec![
                            FieldOption { label: "720p".into(), value: Value::from("1366x768"), gem_multiplier: Some(1.0) },
                            FieldOption { label: "1080p".into(), value: Value::from("1920x1080"), gem_multiplier: Some(1.8) },
                        ],
                        ..Default::default()
                    },
                    SchemaField {
                        name: "duration".into(),
                        kind: FieldKind::Dropdown,
                        default: Value::from(6),
                        options: vec![
                            FieldOption { label: "6 s".into(), value: Value::from(6), gem_multiplier: Some(1.0) },
                            FieldOption { label: "10 s".into(), value: Value::from(10), gem_multiplier: Some(2.0) },
                        ],
                        ..Default::default()
                    },
                ],
                base_cost: Some(560.0),
                min_cost: Some(560.0),
                max_cost: Some(4032.0),
            }),
            ..Default::default()
        }
    }

    #[test]
    fn the_documented_video_example_costs_what_the_docs_say() {
        let mut values = Map::new();
        values.insert("dimensions".into(), Value::from("1920x1080"));
        values.insert("duration".into(), Value::from("10"));
        let estimate = gem(&video(), &values);
        assert!(estimate.exact);
        assert!((estimate.cost.gems - 2016.0).abs() < 1e-6);
        // Defaults cost the base price.
        assert!((gem(&video(), &Map::new()).cost.gems - 560.0).abs() < 1e-6);
    }

    #[test]
    fn a_model_without_a_published_price_says_the_least_and_the_most_it_costs() {
        let mut model = video();
        model.gem_price = Some(0.0);
        if let Some(schema) = &mut model.input_schema {
            (schema.base_cost, schema.min_cost, schema.max_cost) = (Some(0.0), Some(16.0), Some(41_760.0));
        }
        let estimate = gem(&model, &Map::new());
        assert_eq!((estimate.exact, estimate.cost.gems, estimate.open_ended()), (false, 16.0, Some(41_760.0)));
        assert_eq!(estimate.describe(), "from 16 gems");
        let both = estimate + Estimate::exact(Cost::gems(4.0));
        assert_eq!((both.cost.gems, both.at_most().gems), (20.0, 41_764.0), "a plan's most is the sum of its jobs' most");
        assert_eq!(Estimate::exact(Cost::gems(4.0)).at_most(), Cost::gems(4.0));
    }

    #[test]
    fn a_classic_price_is_exact_for_a_listed_size_and_a_cautious_guess_otherwise() {
        let model = Model {
            title: "M".into(),
            config: ModelConfig {
                resolutions: vec![
                    Resolution { width: 512, height: 512, credit_cost: 1.0, ..Default::default() },
                    Resolution { width: 1024, height: 1024, credit_cost: 1.5, ..Default::default() },
                ],
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(classic(&model, 512, 512, 4), Estimate::exact(Cost::credits(4.0)));
        let guess = classic(&model, 640, 640, 2);
        assert!(!guess.exact);
        assert!(guess.cost.credits >= 3.0, "an unknown size is priced at the dearest one");
    }

    #[test]
    fn amounts_read_like_prices() {
        assert_eq!(amount(1.5), "1.5");
        assert_eq!(amount(2.0), "2");
        assert_eq!(amount(0.4 + 0.2), "0.6");
        assert_eq!(Cost { credits: 3.0, gems: 120.0 }.describe(), "3 credits + 120 gems");
        assert_eq!(Cost::credits(1.0).describe(), "1 credit");
    }
}
