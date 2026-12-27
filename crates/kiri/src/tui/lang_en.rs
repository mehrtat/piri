//! ui/lang.rs for the build without the window: English only, so none of the
//! translation files are in the engine's binary. The terminal UI is in English
//! because terminals do not lay out right-to-left text.

pub fn resolve(_pick: Option<&str>) -> &'static str {
    "en"
}

pub fn tr(_lang: &str, en: &str) -> String {
    en.to_owned()
}

/// `{name}` placeholders filled from `vars` in one pass, as lang.rs does.
pub fn fill(s: String, vars: &[(&str, &dyn std::fmt::Display)]) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s.as_str();
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let found = after.find('}').and_then(|close| vars.iter().find(|(k, _)| *k == &after[..close]).map(|(_, v)| (close, v)));
        match found {
            Some((close, v)) => {
                out.push_str(&v.to_string());
                rest = &after[close + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

pub fn os_languages() -> Vec<String> {
    Vec::new()
}

pub fn should_ask(_fresh: bool, _prefs: &serde_json::Value, _os: &[String]) -> bool {
    false
}

pub fn words_js(_tag: &str) -> Option<String> {
    None
}
