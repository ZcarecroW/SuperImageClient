//! Interface text. The app is English only; strings still go through `tr` so a translation
//! table can be added later without touching the screens.

use std::fmt::Display;

/// The text to show for `text` (English is the key).
pub fn tr(text: &'static str) -> &'static str {
    text
}

/// `tr` with `{name}` placeholders filled in: `trf("{n} images", &[("n", &count)])`.
pub fn trf(template: &'static str, values: &[(&str, &dyn Display)]) -> String {
    let mut text = tr(template).to_owned();
    for (name, value) in values {
        text = text.replace(&format!("{{{name}}}"), &value.to_string());
    }
    text
}
