//! Pure helpers for Translate (`src/plugins/translate`) and MessageTranslate (`src/equicordplugins/messageTranslate`, GPL-3.0-or-later):
//! supported service configuration, language tables, CSV exclusion lists, and Google/DeepL/Kagi payload builders.

use serde_json::{Value, json};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TranslateService {
    Google,
    DeeplFree,
    DeeplPro,
    Kagi,
}

impl TranslateService {
    pub(crate) fn parse(raw: &str) -> Self {
        match raw {
            "deepl" => Self::DeeplFree,
            "deepl-pro" => Self::DeeplPro,
            "kagi" => Self::Kagi,
            _ => Self::Google,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ShowOriginalMode {
    NoOrig,
    OrigInSubtext,
    TransInSubtext,
}

impl ShowOriginalMode {
    pub(crate) fn parse(raw: &str) -> Self {
        match raw {
            "orig-in-subtext" => Self::OrigInSubtext,
            "trans-in-subtext" => Self::TransInSubtext,
            _ => Self::NoOrig,
        }
    }
}

pub(crate) const LANGUAGES: &[(&str, &str)] = &[
    ("auto", "Detect language"),
    ("en", "English"),
    ("es", "Spanish"),
    ("fr", "French"),
    ("de", "German"),
    ("it", "Italian"),
    ("pt", "Portuguese"),
    ("ru", "Russian"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("zh-CN", "Chinese (Simplified)"),
    ("zh-TW", "Chinese (Traditional)"),
    ("ar", "Arabic"),
    ("hi", "Hindi"),
    ("tr", "Turkish"),
    ("pl", "Polish"),
    ("nl", "Dutch"),
    ("uk", "Ukrainian"),
    ("vi", "Vietnamese"),
    ("id", "Indonesian"),
    ("th", "Thai"),
    ("sv", "Swedish"),
    ("da", "Danish"),
    ("fi", "Finnish"),
    ("no", "Norwegian"),
    ("cs", "Czech"),
    ("el", "Greek"),
    ("ro", "Romanian"),
    ("hu", "Hungarian"),
    ("he", "Hebrew"),
];

pub(crate) fn parse_csv_set(raw: &str) -> HashSet<String> {
    raw.split(',')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

pub(crate) fn google_translate_url(source: &str, target: &str, text: &str) -> String {
    let sl = if source.trim().is_empty() {
        "auto"
    } else {
        source.trim()
    };
    let tl = if target.trim().is_empty() {
        "en"
    } else {
        target.trim()
    };
    format!(
        "https://translate.googleapis.com/translate_a/single?client=gtx&sl={}&tl={}&dt=t&q={}",
        crate::plugins::encode_query_component(sl),
        crate::plugins::encode_query_component(tl),
        crate::plugins::encode_query_component(text)
    )
}

pub(crate) fn parse_google_gtx_answer(body: &Value) -> Option<(String, String, f64)> {
    let translated: String = body[0]
        .as_array()?
        .iter()
        .filter_map(|part| part[0].as_str())
        .collect();
    if translated.is_empty() {
        return None;
    }
    let src = body[2]
        .as_str()
        .or_else(|| body[8][0][0].as_str())
        .unwrap_or("en")
        .to_owned();
    let confidence = body[6].as_f64().unwrap_or(1.0);
    Some((src, translated, confidence))
}

pub(crate) fn deepl_request(
    pro: bool,
    source: &str,
    target: &str,
    text: &str,
) -> (&'static str, Value) {
    let url = if pro {
        "https://api.deepl.com/v2/translate"
    } else {
        "https://api-free.deepl.com/v2/translate"
    };
    let mut obj = serde_json::Map::new();
    obj.insert("text".into(), json!([text]));
    obj.insert("target_lang".into(), json!(target.to_ascii_uppercase()));
    let src_clean = source.split('-').next().unwrap_or("").trim();
    if !src_clean.is_empty() && !src_clean.eq_ignore_ascii_case("auto") {
        obj.insert("source_lang".into(), json!(src_clean.to_ascii_uppercase()));
    }
    (url, Value::Object(obj))
}

pub(crate) fn parse_deepl_answer(body: &Value) -> Option<(String, String)> {
    let entry = body["translations"].as_array()?.first()?;
    let text = entry["text"].as_str()?.to_owned();
    let src = entry["detected_source_language"]
        .as_str()
        .unwrap_or("en")
        .to_ascii_lowercase();
    Some((src, text))
}

pub(crate) fn kagi_request(source: &str, target: &str, text: &str) -> (&'static str, Value) {
    let from = if source.trim().is_empty() {
        "auto"
    } else {
        source.trim()
    };
    (
        "https://translate.kagi.com/api/translate",
        json!({
            "text": text,
            "from": from,
            "to": target,
        }),
    )
}

pub(crate) fn parse_kagi_answer(body: &Value) -> Option<(String, String)> {
    let text = body["translation"].as_str()?.to_owned();
    let src = body["detected_language"]["label"]
        .as_str()
        .or_else(|| body["detected_language"].as_str())
        .unwrap_or("Detected")
        .to_owned();
    Some((src, text))
}

pub(crate) fn normalize_lang(code: &str) -> String {
    let lower = code.trim().to_ascii_lowercase();
    lower.split(['-', '_']).next().unwrap_or(&lower).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_and_parses_google_deepl_kagi_payloads() {
        let url = google_translate_url("auto", "es", "hello world");
        assert!(url.contains("sl=auto"));
        assert!(url.contains("tl=es"));
        let g = parse_google_gtx_answer(&json!([
            [["hola mundo", "hello world"]],
            null,
            "en",
            null,
            null,
            null,
            0.96
        ]))
        .unwrap();
        assert_eq!(g.0, "en");
        assert_eq!(g.1, "hola mundo");

        let (dl_url, dl_body) = deepl_request(false, "auto", "de", "hi");
        assert_eq!(dl_url, "https://api-free.deepl.com/v2/translate");
        assert_eq!(dl_body["target_lang"], "DE");
        assert!(dl_body.get("source_lang").is_none());

        let parsed = parse_deepl_answer(
            &json!({"translations": [{"detected_source_language": "EN", "text": "Hallo"}]}),
        )
        .unwrap();
        assert_eq!(parsed, ("en".to_owned(), "Hallo".to_owned()));
        assert_eq!(normalize_lang("en-US"), "en");
    }
}
