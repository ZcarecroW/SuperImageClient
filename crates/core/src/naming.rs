//! File names from a template, for images that leave the library (Save to…, cloud downloads,
//! drag and copy as files, watch-folder results): `{prompt}_{date}_{n}` becomes
//! `a red fox in snow_2026-12-02_001.png`.
//!
//! Pure text, no clock and no file system: the caller supplies the values, with the date and the
//! time already formatted in local time. Every result is a valid file name on Windows, macOS and
//! Linux (and on exFAT or SMB shares reached from any of them).

use crate::library::MediaKind;

/// The template used until the user picks another one (Settings → Export).
pub const DEFAULT_TEMPLATE: &str = "{prompt}_{date}_{n}";
/// The stem used when a template renders to nothing usable.
pub const FALLBACK_STEM: &str = "image";
/// Longest `{prompt}` value, in characters (cut at a word boundary).
pub const MAX_PROMPT_CHARS: usize = 48;
/// Longest value of the other text placeholders, in characters.
pub const MAX_VALUE_CHARS: usize = 64;
/// Longest stem, in bytes. File systems allow 255 per name; this leaves room for " (9999)" and an
/// extension, and keeps whole paths short for Windows programs that stop at 260 characters.
pub const MAX_STEM_BYTES: usize = 150;
/// Longest template kept in the settings, in characters.
pub const MAX_TEMPLATE_CHARS: usize = 256;
/// The fewest digits of `{n}` (`001`); more when a save has more files.
pub const MIN_COUNTER_DIGITS: usize = 3;

/// Every placeholder and what it stands for, for the settings hint.
pub const PLACEHOLDERS: &[(&str, &str)] = &[
    ("{prompt}", "the first words of the prompt"),
    ("{model}", "the model"),
    ("{seed}", "the seed"),
    ("{w}", "the width in pixels"),
    ("{h}", "the height in pixels"),
    ("{date}", "the day it was made, 2026-12-02"),
    ("{time}", "the time it was made, 153012"),
    ("{n}", "a number counting up within one save: 001, 002 …"),
    ("{id}", "the library or Supermachine id"),
    ("{name}", "the original file name"),
    ("{tool}", "the tool that made it: upscaled, edited …"),
];

/// Characters no file name may contain on Windows (and `/` on every system; `:` on macOS).
const ILLEGAL: [char; 9] = ['<', '>', ':', '"', '/', '\\', '|', '?', '*'];
/// Characters that join the parts of a name. An empty placeholder takes one neighbour with it,
/// so `{prompt}_{seed}_{n}` without a seed gives `fox_001`, not `fox__001`.
const SEPARATORS: [char; 4] = ['_', '-', ' ', '.'];

/// The values for one file. Text is used as given and cleaned while rendering.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NameFields {
    pub prompt: String,
    pub model: String,
    pub seed: Option<u64>,
    /// 0 = unknown (renders as nothing).
    pub width: u32,
    pub height: u32,
    /// `YYYY-MM-DD`, local time.
    pub date: String,
    /// `HHMMSS`, local time.
    pub time: String,
    /// The library id, or the Supermachine id for a cloud image.
    pub id: String,
    /// The original file name without its extension.
    pub name: String,
    /// The tool that made the image (see [`tool_name`]), empty for generated images.
    pub tool: String,
}

/// The file-name stem (no extension) for file `n` (1-based) of a save of `total` files.
/// Unknown placeholders and stray braces stay as they are; the result is never empty.
pub fn render_stem(template: &str, fields: &NameFields, n: usize, total: usize) -> String {
    let mut out = String::new();
    // An empty value at the very start: the separator right after it goes too.
    let mut drop_next_separator = false;
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        push_literal(&mut out, &rest[..open], &mut drop_next_separator);
        let tail = &rest[open + 1..];
        let placeholder = tail.find('}').and_then(|close| {
            let key = &tail[..close];
            value_of(key, fields, n, total).map(|value| (value, &tail[close + 1..]))
        });
        match placeholder {
            Some((value, after)) => {
                if value.is_empty() {
                    if out.ends_with(SEPARATORS) {
                        out.pop();
                    } else if out.is_empty() {
                        drop_next_separator = true;
                    }
                } else {
                    out.push_str(&value);
                    drop_next_separator = false;
                }
                rest = after;
            }
            None => {
                // Not a placeholder: keep the brace and go on after it.
                push_literal(&mut out, "{", &mut drop_next_separator);
                rest = tail;
            }
        }
    }
    push_literal(&mut out, rest, &mut drop_next_separator);
    sanitize_stem(&out)
}

/// The whole file name: the rendered stem and `extension` (cleaned; none if it is not 1-8
/// letters or digits).
pub fn file_name(template: &str, fields: &NameFields, n: usize, total: usize, extension: &str) -> String {
    with_extension(render_stem(template, fields, n, total), extension)
}

/// Makes any name valid on every system: illegal and control characters become `_`, leading
/// dots and spaces and trailing dots and spaces go, Windows device names (`CON`, `nul.png`,
/// `COM1` …) get a `_` in front, the stem is cut to [`MAX_STEM_BYTES`], and an empty name
/// becomes [`FALLBACK_STEM`]. A final `.ext` of 1-8 letters or digits is kept as the extension.
pub fn sanitize_file_name(name: &str) -> String {
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if clean_extension(extension).is_some() && !stem.trim_matches(SEPARATORS).is_empty() => (stem, extension),
        _ => (name, ""),
    };
    with_extension(sanitize_stem(stem), extension)
}

/// The `{prompt}` value: the first words of `prompt`, at most [`MAX_PROMPT_CHARS`] characters.
/// Letters, digits and `-` make words; apostrophes are dropped; everything else (punctuation,
/// weights like `(word:1.2)`, wildcard underscores) separates words.
pub fn prompt_words(prompt: &str) -> String {
    let mut out = String::new();
    let mut chars = 0;
    let cleaned: String = prompt.chars().filter(|c| !matches!(c, '\'' | '\u{2019}')).collect();
    for word in cleaned.split(|c: char| !(c.is_alphanumeric() || c == '-')).map(|word| word.trim_matches('-')).filter(|word| !word.is_empty()) {
        let length = word.chars().count();
        let needed = if out.is_empty() { length } else { length + 1 };
        if chars + needed > MAX_PROMPT_CHARS {
            if out.is_empty() {
                // One very long word: keep its start.
                out.extend(word.chars().take(MAX_PROMPT_CHARS));
            }
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
        chars += needed;
    }
    out
}

/// The `{tool}` value for a library entry: what a tool did to it, empty for generated, imported
/// and video entries.
pub fn tool_name(kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::Upscaled => "upscaled",
        MediaKind::BackgroundRemoved => "no background",
        MediaKind::FaceSwapped => "face swapped",
        MediaKind::Edited => "edited",
        MediaKind::Reimagined => "reimagined",
        MediaKind::Generated | MediaKind::Video | MediaKind::Imported => "",
    }
}

/// Digits of `{n}` in a save of `total` files.
pub fn counter_width(total: usize) -> usize {
    total.max(1).to_string().len().max(MIN_COUNTER_DIGITS)
}

/// A template as the settings keep it: trimmed and at most [`MAX_TEMPLATE_CHARS`] characters;
/// an empty one is the default.
pub fn normalize_template(template: &str) -> String {
    let template: String = template.trim().chars().filter(|c| !c.is_control()).take(MAX_TEMPLATE_CHARS).collect();
    if template.trim().is_empty() { DEFAULT_TEMPLATE.to_owned() } else { template.trim().to_owned() }
}

fn value_of(key: &str, fields: &NameFields, n: usize, total: usize) -> Option<String> {
    let number = |value: u32| if value == 0 { String::new() } else { value.to_string() };
    Some(match key {
        "prompt" => prompt_words(&fields.prompt),
        "model" => clean_value(&fields.model),
        "seed" => fields.seed.map(|seed| seed.to_string()).unwrap_or_default(),
        "w" => number(fields.width),
        "h" => number(fields.height),
        "date" => clean_value(&fields.date),
        "time" => clean_value(&fields.time),
        "n" => format!("{n:0width$}", width = counter_width(total.max(n))),
        "id" => clean_value(&fields.id),
        "name" => clean_value(&fields.name),
        "tool" => clean_value(&fields.tool),
        _ => return None,
    })
}

fn push_literal(out: &mut String, literal: &str, drop_next_separator: &mut bool) {
    for c in literal.chars() {
        if std::mem::take(drop_next_separator) && out.is_empty() && SEPARATORS.contains(&c) {
            continue;
        }
        out.push(c);
    }
}

/// A placeholder value: illegal characters become spaces, white space collapses, at most
/// [`MAX_VALUE_CHARS`] characters.
fn clean_value(value: &str) -> String {
    let spaced: String = value.chars().map(|c| if is_illegal(c) || is_invisible(c) { ' ' } else { c }).collect();
    spaced.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(MAX_VALUE_CHARS).collect::<String>().trim().to_owned()
}

/// A stem valid on every system (see [`sanitize_file_name`]).
fn sanitize_stem(stem: &str) -> String {
    let cleaned: String = stem.chars().filter(|c| !is_invisible(*c)).map(|c| if is_illegal(c) { '_' } else { c }).collect();
    // Windows drops trailing dots and spaces; a leading dot hides the file on macOS and Linux.
    let mut stem = cleaned.trim_matches(|c| c == ' ' || c == '.').to_owned();
    if stem.len() > MAX_STEM_BYTES {
        let mut cut = MAX_STEM_BYTES;
        while !stem.is_char_boundary(cut) {
            cut -= 1;
        }
        stem.truncate(cut);
        stem = stem.trim_end_matches([' ', '.']).to_owned();
    }
    if stem.is_empty() {
        return FALLBACK_STEM.to_owned();
    }
    if is_windows_device_name(&stem) {
        stem.insert(0, '_');
    }
    stem
}

fn with_extension(stem: String, extension: &str) -> String {
    match clean_extension(extension) {
        Some(extension) => format!("{stem}.{extension}"),
        None => stem,
    }
}

/// 1-8 ASCII letters or digits, lower case, without the dot.
fn clean_extension(extension: &str) -> Option<String> {
    let extension = extension.trim().trim_start_matches('.').to_ascii_lowercase();
    (!extension.is_empty() && extension.len() <= 8 && extension.chars().all(|c| c.is_ascii_alphanumeric())).then_some(extension)
}

fn is_illegal(c: char) -> bool {
    c.is_control() || ILLEGAL.contains(&c)
}

/// Zero-width characters and text-direction overrides: invisible, and able to make
/// `gnp.exe` look like `exe.png`.
fn is_invisible(c: char) -> bool {
    matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}')
}

/// `CON`, `PRN`, `AUX`, `NUL`, `COM0`-`COM9`, `LPT0`-`LPT9` (also with ¹²³), `CONIN$` and
/// `CONOUT$` are devices on Windows, whatever the extension (`nul.png`, `con.tar.gz`).
fn is_windows_device_name(stem: &str) -> bool {
    let first = stem.split('.').next().unwrap_or(stem).trim_end().to_uppercase();
    let mut chars = first.chars();
    let prefix: String = chars.by_ref().take(3).collect();
    let rest: Vec<char> = chars.collect();
    let numbered =
        matches!(prefix.as_str(), "COM" | "LPT") && matches!(rest.as_slice(), [digit] if digit.is_ascii_digit() || matches!(digit, '¹' | '²' | '³'));
    numbered || matches!(first.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fox() -> NameFields {
        NameFields {
            prompt: "A red fox, in snow (masterpiece:1.2), __lighting__".into(),
            model: "Flux Dev / Turbo".into(),
            seed: Some(42),
            width: 1024,
            height: 768,
            date: "2026-12-02".into(),
            time: "153012".into(),
            id: "17".into(),
            name: "20261202-153012-abc".into(),
            tool: String::new(),
        }
    }

    /// True if `name` would be refused or changed by Windows, macOS or Linux.
    fn invalid_anywhere(name: &str) -> bool {
        name.is_empty()
            || name.chars().any(|c| c.is_control() || ILLEGAL.contains(&c))
            || name.ends_with(['.', ' '])
            || name.starts_with(['.', ' '])
            || is_windows_device_name(name)
            || name.len() > 255
    }

    #[test]
    fn the_default_template_gives_prompt_words_the_date_and_a_padded_number() {
        let name = file_name(DEFAULT_TEMPLATE, &fox(), 7, 12, "PNG");
        assert_eq!(name, "A red fox in snow masterpiece 1 2 lighting_2026-12-02_007.png");
    }

    #[test]
    fn every_placeholder_is_replaced_and_unknown_ones_stay_literal() {
        let stem = render_stem("{model}-{seed}-{w}x{h}-{time}-{id}-{name}-{nope}-{n}", &fox(), 1, 1);
        assert_eq!(stem, "Flux Dev Turbo-42-1024x768-153012-17-20261202-153012-abc-{nope}-001");
        assert_eq!(render_stem("{prompt", &fox(), 1, 1), "{prompt");
        assert_eq!(render_stem("{{n}}", &fox(), 1, 1), "{001}");
        for (placeholder, _) in PLACEHOLDERS {
            assert!(!render_stem(placeholder, &NameFields { tool: "edited".into(), ..fox() }, 1, 1).contains('{'), "{placeholder} is not replaced");
        }
    }

    #[test]
    fn the_counter_grows_with_the_save_and_counts_within_it() {
        assert_eq!(render_stem("{n}", &fox(), 1, 5), "001");
        assert_eq!(render_stem("{n}", &fox(), 1234, 2000), "1234");
        assert_eq!(render_stem("{n}", &fox(), 2, 2000), "0002");
        let names: Vec<String> = (1..=150).map(|n| render_stem("{n}", &fox(), n, 150)).collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted, "padded numbers sort like the numbers");
    }

    #[test]
    fn an_empty_value_takes_one_separator_with_it() {
        let no_seed = NameFields { seed: None, ..fox() };
        assert_eq!(render_stem("{date}_{seed}_{n}", &no_seed, 3, 9), "2026-12-02_003");
        assert_eq!(render_stem("{seed}_{date}", &no_seed, 1, 1), "2026-12-02");
        assert_eq!(render_stem("{date} - {tool}", &no_seed, 1, 1), "2026-12-02 -", "only one neighbour goes");
    }

    #[test]
    fn empty_results_fall_back_to_a_safe_stem() {
        let empty = NameFields::default();
        for template in ["", "{prompt}", "{seed}_{model}", " . ", "...", "{tool}.{w}"] {
            assert_eq!(render_stem(template, &empty, 1, 1), FALLBACK_STEM, "{template:?}");
        }
        assert_eq!(file_name("{seed}", &empty, 1, 1, "webp"), "image.webp");
    }

    #[test]
    fn names_are_valid_on_every_system_whatever_goes_in() {
        let hostile = NameFields {
            prompt: "con".into(),
            model: "a/b\\c:d*e?f\"g<h>i|j\u{0}k\u{7}".into(),
            date: "..".into(),
            time: "12:30:00".into(),
            id: "../../etc/passwd".into(),
            name: "x\u{202E}gnp.exe".into(),
            tool: " ".repeat(400),
            ..NameFields::default()
        };
        for template in [
            "{prompt}",
            "{model}",
            "{id}",
            "{name}",
            "{date}{time}",
            "nul",
            "COM1.{n}",
            "lpt²",
            "CONOUT$",
            " ..{model}.. ",
            "{tool}",
            "a<b>c",
            "trailing. . .",
            &"x".repeat(1000),
            &"é".repeat(400),
            &"{prompt}".repeat(40),
        ] {
            let stem = render_stem(template, &hostile, 1, 1);
            assert!(!invalid_anywhere(&stem), "{template:?} gave {stem:?}");
            assert!(stem.len() <= MAX_STEM_BYTES + 1, "{template:?} gave {} bytes", stem.len());
            assert!(!stem.contains('\u{202E}'));
            let name = file_name(template, &hostile, 1, 1, "png");
            assert!(name.ends_with(".png") && !invalid_anywhere(&name), "{template:?} gave {name:?}");
        }
    }

    #[test]
    fn device_names_are_caught_with_any_extension_and_case() {
        for reserved in ["CON", "con", "Nul.png", "aux.tar.gz", "COM1", "lpt9.jpg", "com¹", "PRN ", "conin$"] {
            assert!(is_windows_device_name(reserved), "{reserved}");
            assert!(sanitize_file_name(reserved).starts_with('_'), "{reserved}");
        }
        for fine in ["console", "COM10", "LPT", "nullable.png", "acon"] {
            assert!(!is_windows_device_name(fine), "{fine}");
        }
    }

    #[test]
    fn sanitizing_a_whole_name_keeps_a_real_extension_only() {
        assert_eq!(sanitize_file_name("sunset.PNG"), "sunset.png");
        assert_eq!(sanitize_file_name("a:b.jpg"), "a_b.jpg");
        assert_eq!(sanitize_file_name(".hidden"), "hidden");
        assert_eq!(sanitize_file_name("archive.tar.gz"), "archive.tar.gz");
        assert_eq!(sanitize_file_name("odd.ext with space"), "odd.ext with space");
        assert_eq!(sanitize_file_name(""), FALLBACK_STEM);
        assert_eq!(sanitize_file_name(".png"), "png");
    }

    #[test]
    fn prompt_words_stop_at_a_word_boundary() {
        let long = "the quick brown fox jumps over the lazy dog near the river bank at dawn";
        let words = prompt_words(long);
        assert!(words.chars().count() <= MAX_PROMPT_CHARS);
        assert!(long.starts_with(&words), "{words}");
        assert!(long[words.len()..].starts_with(' '), "cut between words: {words}");
        assert_eq!(prompt_words("don't  stop -- sci-fi"), "dont stop sci-fi");
        assert_eq!(prompt_words(&"x".repeat(100)).len(), MAX_PROMPT_CHARS);
        assert_eq!(prompt_words(" ,,, "), "");
    }

    #[test]
    fn templates_in_settings_are_trimmed_capped_and_never_empty() {
        assert_eq!(normalize_template("   "), DEFAULT_TEMPLATE);
        assert_eq!(normalize_template(" {n}\n"), "{n}");
        assert_eq!(normalize_template(&"a".repeat(1000)).chars().count(), MAX_TEMPLATE_CHARS);
    }
}
