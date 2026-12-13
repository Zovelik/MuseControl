//! The interface's language: French (the language the texts are written in) or English.
//!
//! The Slint texts are marked with `@tr()` and translated by Slint from
//! `app/translations/<lang>/LC_MESSAGES/musecontrol.po`, bundled into the program. The
//! texts made here in Rust go through [`tr`], which reads the same file.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

static ENGLISH: AtomicBool = AtomicBool::new(false);

/// The languages offered, as kept in the settings.
pub const AUTO: &str = "auto";
pub const FRENCH: &str = "fr";
pub const ENGLISH_CODE: &str = "en";

/// Turns a setting ("auto", "fr", "en") into the language to use: "auto" follows the
/// system's language, French for a French system and English otherwise.
pub fn resolve(setting: &str) -> &'static str {
    match setting {
        FRENCH => FRENCH,
        ENGLISH_CODE => ENGLISH_CODE,
        _ => {
            if system_language().starts_with("fr") {
                FRENCH
            } else {
                ENGLISH_CODE
            }
        }
    }
}

/// The system's interface language, as a lowercase code ("fr-fr", "en-us", ...).
pub fn system_language() -> String {
    #[cfg(windows)]
    {
        use windows::Win32::Globalization::GetUserDefaultUILanguage;
        // SAFETY: no arguments; returns a LANGID.
        let id = unsafe { GetUserDefaultUILanguage() };
        // The primary language is the low 10 bits: 0x0C is French, 0x09 English.
        match id & 0x3ff {
            0x0c => "fr".to_owned(),
            0x09 => "en".to_owned(),
            _ => "other".to_owned(),
        }
    }
    #[cfg(not(windows))]
    {
        ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .find_map(|v| std::env::var(v).ok().filter(|s| !s.is_empty()))
            .unwrap_or_default()
            .to_lowercase()
    }
}

/// Uses a language ("fr" or "en") from now on, for the Slint texts and for [`tr`].
pub fn select(lang: &str) {
    let english = lang == ENGLISH_CODE;
    ENGLISH.store(english, Ordering::Relaxed);
    // French is the language of the texts themselves: no translation to select.
    let _ = slint::select_bundled_translation(if english { "en" } else { "" });
}

pub fn is_english() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}

/// The English texts of the Rust side, by their French text.
fn english() -> &'static HashMap<String, String> {
    static TABLE: OnceLock<HashMap<String, String>> = OnceLock::new();
    TABLE.get_or_init(|| {
        parse_po(include_str!(
            "../translations/en/LC_MESSAGES/musecontrol.po"
        ))
    })
}

/// The translated entries of a .po file: msgid → msgstr.
fn parse_po(text: &str) -> HashMap<String, String> {
    fn unquote(s: &str) -> String {
        let s = s.trim();
        let s = s
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .unwrap_or(s);
        let mut out = String::new();
        let mut chars = s.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some(o) => out.push(o),
                    None => {}
                }
            } else {
                out.push(c);
            }
        }
        out
    }
    let mut map = HashMap::new();
    let (mut ctx, mut id, mut tr) = (String::new(), String::new(), String::new());
    let mut field = 0; // 1 msgctxt, 2 msgid, 3 msgstr
    let mut flush = |ctx: &mut String, id: &mut String, tr: &mut String| {
        if !id.is_empty() && !tr.is_empty() {
            map.insert(std::mem::take(id), std::mem::take(tr));
        }
        ctx.clear();
        id.clear();
        tr.clear();
    };
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("msgctxt ") {
            flush(&mut ctx, &mut id, &mut tr);
            ctx = unquote(rest);
            field = 1;
        } else if let Some(rest) = line.strip_prefix("msgid ") {
            if field != 1 {
                flush(&mut ctx, &mut id, &mut tr);
            }
            id = unquote(rest);
            field = 2;
        } else if let Some(rest) = line.strip_prefix("msgstr ") {
            tr = unquote(rest);
            field = 3;
        } else if line.starts_with('"') {
            let more = unquote(line);
            match field {
                1 => ctx.push_str(&more),
                2 => id.push_str(&more),
                3 => tr.push_str(&more),
                _ => {}
            }
        } else if line.is_empty() {
            flush(&mut ctx, &mut id, &mut tr);
            field = 0;
        }
    }
    flush(&mut ctx, &mut id, &mut tr);
    map
}

/// A text of the interface, in the language in use. `{}` in it are filled by [`fill`].
pub fn tr(french: &str) -> String {
    match english().get(french) {
        Some(t) if is_english() => t.clone(),
        _ => french.to_owned(),
    }
}

/// Whether a text has its English (for the tests of the texts kept elsewhere).
#[cfg(test)]
pub fn has_english(french: &str) -> bool {
    english().contains_key(french)
}

/// A translated text with its `{}` filled in order.
pub fn fill(french: &str, args: &[&dyn std::fmt::Display]) -> String {
    let mut out = tr(french);
    for a in args {
        out = out.replacen("{}", &a.to_string(), 1);
    }
    out
}

/// "1 titre" / "3 titres": the singular for 0 and 1 in French, for 1 only in English.
pub fn plural(n: usize, one: &str, many: &str) -> String {
    let single = if is_english() { n == 1 } else { n <= 1 };
    fill(if single { one } else { many }, &[&n])
}

/// A decimal number as written in the language in use ("1,5" or "1.5").
pub fn decimal(text: &str) -> String {
    if is_english() {
        text.replace(',', ".")
    } else {
        text.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_entries_are_read_from_the_po_file() {
        let po = "msgid \"\"\nmsgstr \"Content-Type: text/plain\"\n\n#: a.slint:1\nmsgid \"Lire\"\nmsgstr \"Play\"\n\nmsgid \"Vide\"\nmsgstr \"\"\n\nmsgid \"\"\n\"Long \"\n\"texte\"\nmsgstr \"Long \"\n\"text\"\n";
        let m = parse_po(po);
        assert_eq!(m.get("Lire").map(String::as_str), Some("Play"));
        assert_eq!(m.get("Long texte").map(String::as_str), Some("Long text"));
        assert_eq!(m.len(), 2, "neither the header nor an untranslated entry");
    }

    /// The literals given to `tr`, `fill`, `plural` and the context menu's `entry` in the
    /// app's sources.
    fn literals_in_sources() -> Vec<String> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        for f in std::fs::read_dir(dir).unwrap() {
            let path = f.unwrap().path();
            if path.extension().is_none_or(|e| e != "rs") || path.ends_with("i18n.rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            // Tests use French texts of their own.
            let text = text.split("#[cfg(test)]").next().unwrap_or_default();
            for call in ["tr(", "fill(", "plural(", "entry("] {
                for (at, _) in text.match_indices(call) {
                    let before = text[..at].chars().last().unwrap_or(' ');
                    if before.is_alphanumeric() || before == '_' {
                        continue;
                    }
                    // The call's literals up to its closing parenthesis (none nests a call).
                    let mut literals = Vec::new();
                    let mut current: Option<String> = None;
                    for c in text[at + call.len()..].chars() {
                        match (&mut current, c) {
                            (None, ')') => break,
                            (None, '"') => current = Some(String::new()),
                            (Some(_), '"') => literals.extend(current.take()),
                            (Some(l), c) => l.push(c),
                            (None, _) => {}
                        }
                    }
                    let args = text[at + call.len()..].trim_start();
                    if call == "entry(" {
                        // Only a label written there: entry(&play, ...) is translated already.
                        if args.starts_with('"') {
                            found.extend(literals.into_iter().next());
                        }
                    } else {
                        found.extend(literals);
                    }
                }
            }
        }
        found
    }

    #[test]
    fn every_text_written_in_rust_is_in_the_po_file() {
        let english = english();
        let mut texts = literals_in_sources();
        for d in crate::settings::DEFS {
            texts.push(d.title.to_owned());
            texts.push(d.note.to_owned());
            texts.push(d.group.to_owned());
            if let crate::settings::Kind::Choice(choices) = d.kind {
                texts.extend(choices.iter().map(|(_, l)| (*l).to_owned()));
            }
        }
        texts.extend(
            [
                music::browse::VARIOUS,
                music::browse::UNKNOWN_ARTIST,
                music::browse::NO_GENRE,
            ]
            .map(str::to_owned),
        );
        texts.retain(|t| t.chars().any(char::is_alphabetic));
        let missing: Vec<&String> = texts.iter().filter(|t| !english.contains_key(*t)).collect();
        assert!(missing.is_empty(), "not in the .po file: {missing:?}");
    }

    #[test]
    fn every_rust_text_has_its_english() {
        // Every entry of the file has a translation (an empty msgstr would show French).
        let po = include_str!("../translations/en/LC_MESSAGES/musecontrol.po");
        let mut missing = Vec::new();
        let mut last_id = String::new();
        let mut lines = po.lines().peekable();
        while let Some(l) = lines.next() {
            if let Some(rest) = l.strip_prefix("msgid ") {
                last_id = rest.to_owned();
            }
            if l == "msgstr \"\""
                && last_id != "\"\""
                && lines.peek().is_none_or(|n| !n.starts_with('"'))
            {
                missing.push(last_id.clone());
            }
        }
        assert!(missing.is_empty(), "untranslated: {missing:?}");
    }
}
