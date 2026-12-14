//! Formatter tests against real messages of the pinned build's catalogs. The foreign catalogs are read from
//! `design/snapshot/dumps/STRINGS/` (local only, `tools/dump-strings.mjs`); en-US is the compiled-in one.

use super::*;
use std::path::PathBuf;

fn dump(locale: &str) -> Option<String> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../design/snapshot/dumps/STRINGS")
        .join(format!("{locale}.json"));
    match std::fs::read_to_string(&path) {
        Ok(json) => Some(json),
        Err(_) => {
            eprintln!("{} is missing: run tools/dump-strings.mjs", path.display());
            None
        }
    }
}

fn catalog(locale: &str) -> Option<&'static Catalog> {
    static CACHE: OnceLock<std::sync::Mutex<HashMap<String, &'static Catalog>>> = OnceLock::new();
    let mut cache = CACHE.get_or_init(Default::default).lock().unwrap();
    if let Some(found) = cache.get(locale) {
        return Some(found);
    }
    let parsed: &'static Catalog =
        Box::leak(Box::new(Catalog::parse(locale, &[&dump(locale)?]).unwrap()));
    cache.insert(locale.to_owned(), parsed);
    Some(parsed)
}

/// A locale's catalogs of every loader, read from the pinned build's chunk files in `design/snapshot/assets/`.
fn every_catalog(locale: &str) -> Option<&'static Catalog> {
    let assets = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../design/snapshot/assets");
    let mut jsons = Vec::new();
    for file in chunk_files(locale) {
        let Ok(source) = std::fs::read_to_string(assets.join(file)) else {
            eprintln!("{file} is missing from design/snapshot/assets");
            return None;
        };
        jsons.push(catalog_json(&source).unwrap_or_else(|| panic!("{file} holds a catalog")));
    }
    let jsons: Vec<&str> = jsons.iter().map(String::as_str).collect();
    Some(Box::leak(Box::new(Catalog::parse(locale, &jsons).unwrap())))
}

fn plain_in(locale: &str, key: &str, values: &Args<'_>) -> Option<String> {
    let catalog = if locale == DEFAULT_LOCALE {
        en_us()
    } else {
        catalog(locale)?
    };
    let message = catalog
        .get(key)
        .unwrap_or_else(|| panic!("{locale} has {key}"));
    Some(format::plain(
        &message.nodes,
        values,
        locale_data::formatters(locale),
    ))
}

/// "Added {name}. {count, plural, =0 {...} one {# recipient selected} other {...}}." (`u2qHzE`).
fn recipients(locale: &str, count: f64) -> Option<String> {
    plain_in(
        locale,
        "u2qHzE",
        &[("name", Arg::from("Ann")), ("count", Arg::Num(count))],
    )
}

#[test]
fn english_plural_exact_and_categories() {
    assert_eq!(
        recipients("en-US", 0.0).unwrap(),
        "Added Ann. No recipients selected."
    );
    assert_eq!(
        recipients("en-US", 1.0).unwrap(),
        "Added Ann. 1 recipient selected."
    );
    assert_eq!(
        recipients("en-US", 1234.0).unwrap(),
        "Added Ann. 1,234 recipients selected."
    );
}

#[test]
fn russian_plural_one_few_many_other() {
    let Some(_) = catalog("ru") else { return };
    let at = |count| recipients("ru", count).unwrap();
    assert_eq!(at(0.0), "Пользователь Ann добавлен. Получатели не выбраны.");
    assert_eq!(
        at(1.0),
        "Пользователь Ann добавлен. Выбран 1\u{a0}получатель."
    );
    assert_eq!(
        at(21.0),
        "Пользователь Ann добавлен. Выбран 21\u{a0}получатель."
    );
    assert_eq!(
        at(3.0),
        "Пользователь Ann добавлен. Выбрано 3\u{a0}получателя."
    );
    assert_eq!(
        at(5.0),
        "Пользователь Ann добавлен. Выбрано 5\u{a0}получателей."
    );
    assert_eq!(
        at(11.0),
        "Пользователь Ann добавлен. Выбрано 11\u{a0}получателей."
    );
    // A fraction is `other` in Russian; `#` is the locale's number, grouped with a no-break space.
    assert_eq!(
        at(1.5),
        "Пользователь Ann добавлен. Выбрано 1,5\u{a0}получателей."
    );
    assert_eq!(
        at(1000.0),
        "Пользователь Ann добавлен. Выбрано 1\u{a0}000\u{a0}получателей."
    );
}

#[test]
fn polish_plural_few_and_many() {
    let Some(_) = catalog("pl") else { return };
    let at = |count| recipients("pl", count).unwrap();
    assert_eq!(at(1.0), "Dodano Ann. 1 odbiorca wybrany.");
    assert_eq!(at(22.0), "Dodano Ann. 22 odbiorcy wybrani.");
    assert_eq!(at(12.0), "Dodano Ann. 12 odbiorców wybranych.");
    assert_eq!(at(25.0), "Dodano Ann. 25 odbiorców wybranych.");
    // Polish groups from five digits on (CLDR minimumGroupingDigits 2).
    assert_eq!(at(1000.0), "Dodano Ann. 1000 odbiorców wybranych.");
}

#[test]
fn czech_few_and_numbers_inside_options() {
    let Some(_) = catalog("cs") else { return };
    assert_eq!(
        recipients("cs", 4.0).unwrap(),
        "Přidaný příjemce: Ann. 4\u{a0}vybraní příjemci."
    );
    // Turkish and Japanese write the count with a Number node inside `other`.
    if catalog("tr").is_some() {
        assert_eq!(
            recipients("tr", 1000.0).unwrap(),
            "Ann eklendi. 1.000 alıcı seçildi."
        );
    }
    if catalog("ja").is_some() {
        assert_eq!(
            recipients("ja", 1000.0).unwrap(),
            "Annを追加しました。1,000人の受信者が選択されました。"
        );
    }
}

#[test]
fn select_with_booleans_and_strings() {
    // "Noise cancellation is {enabled, select, ...} by the {inputProfile, select, ...} input profile." (`/tqmfM`).
    let values = [
        ("enabled", Arg::from(false)),
        ("inputProfile", Arg::from("STUDIO")),
    ];
    assert_eq!(
        plain_in("en-US", "/tqmfM", &values).unwrap(),
        "Noise cancellation is disabled by the Studio input profile."
    );
    let other = [
        ("enabled", Arg::from("maybe")),
        ("inputProfile", Arg::from("NONE")),
    ];
    assert_eq!(
        plain_in("en-US", "/tqmfM", &other).unwrap(),
        "Noise cancellation is controlled by the selected input profile."
    );
    // "Monthly on the {nth, select, 1 {first} ...} {weekday}" with a number for the select (`mjOEBk`).
    if catalog("ru").is_some() {
        let values = [("nth", Arg::Num(2.0)), ("weekday", Arg::from("вторник"))];
        assert_eq!(
            plain_in("ru", "mjOEBk", &values).unwrap(),
            "Ежемесячно (каждый второй день: вторник)"
        );
    }
}

#[test]
fn tags_inside_plural_options_keep_the_pound() {
    // "{emojiName} Super reacted by {a} and {n, plural, one {$link[1 other]} other {$link[# others]}}" (`G98B0W`).
    let values = [
        ("emojiName", Arg::from(":fire:")),
        ("a", Arg::from("Ann")),
        ("n", Arg::Num(3.0)),
        ("onClick", Arg::from("")),
    ];
    assert_eq!(
        plain_in("en-US", "G98B0W", &values).unwrap(),
        ":fire: Super reacted by Ann and 3 others"
    );
    if catalog("pl").is_some() {
        let mut one = values.clone();
        one[2].1 = Arg::Num(1.0);
        assert_eq!(
            plain_in("pl", "G98B0W", &one).unwrap(),
            "Użytkownik Ann i 1 inny użyli superreakcji z emoji :fire:"
        );
    }
}

#[test]
fn reserialize_writes_icu_source_and_markdown() {
    let nodes = &en_us().get("u2qHzE").unwrap().nodes;
    assert_eq!(
        format::reserialize(nodes),
        "Added {name}. {count, plural, =0 {No recipients selected} one {# recipient selected} other {# recipients selected}}."
    );
    let nodes = &en_us().get("G98B0W").unwrap().nodes;
    assert!(
        format::reserialize(nodes)
            .ends_with("one {[1 other]({onClick})} other {[# others]({onClick})}}")
    );
}

#[test]
fn locale_names_are_under_the_hash_of_their_code() {
    // `runtimeHashMessageKey("tr")`: module 226536 reads "Turkish" / "Türkçe" there.
    assert_eq!(message_key("tr"), "N4rhgZ");
    assert!(en_us_text(&message_key("ja")).is_some());
    for code in locales().filter(|code| *code != "id") {
        assert!(
            en_us_text(&message_key(code)).is_some(),
            "{code} has a localized name"
        );
    }
}

#[test]
fn the_reverse_table_is_the_literal_en_us_messages() {
    // Regenerate with tools/gen-intl.py when this fails.
    let mut literal = 0;
    en_us().each_message(|key, message| {
        if let Some(text) = ast::literal(&message.nodes).filter(|text| !text.is_empty()) {
            literal += 1;
            assert!(keys_of(&text).any(|known| known == key), "{key} {text:?}");
        }
    });
    assert_eq!(literal, reverse::REVERSE.len());
    assert!(
        reverse::REVERSE
            .windows(2)
            .all(|pair| pair[0].0 <= pair[1].0)
    );
}

#[test]
fn newer_build_messages_fall_back_to_english_in_other_locales() {
    // `en-US.newer.json` is merged into en-US only; a German catalog has none of its keys.
    let newer: serde_json::Value =
        serde_json::from_str(include_str!("../data/en-US.newer.json")).unwrap();
    let keys: Vec<&String> = newer["messages"].as_object().unwrap().keys().collect();
    assert!(!keys.is_empty());
    let german: &'static Catalog = Box::leak(Box::new(
        Catalog::parse("de", &[r#"{"xNiB/O":["Empfohlen"]}"#]).unwrap(),
    ));
    let (locale, found) = message_in("de", Some(german), "xNiB/O").unwrap();
    assert_eq!(locale, "de");
    assert_eq!(found.text.as_deref(), Some("Empfohlen"));
    for key in keys {
        let (locale, found) =
            message_in("de", Some(german), key).unwrap_or_else(|| panic!("{key} resolves"));
        assert_eq!(locale, DEFAULT_LOCALE, "{key}");
        assert!(std::ptr::eq(found, en_us().get(key).unwrap()), "{key}");
    }
    let (_, daily) = message_in("de", Some(german), "a05zGh").unwrap();
    assert_eq!(daily.text.as_deref(), Some("Daily deals"));
    // The pinned German catalogs, when present, lack them too.
    if let Some(pinned) = every_catalog("de") {
        assert!(pinned.get("a05zGh").is_none());
        assert_eq!(
            message_in("de", Some(pinned), "a05zGh").unwrap().0,
            DEFAULT_LOCALE
        );
    }
}

#[test]
fn ambiguous_literals_resolve_by_their_translations() {
    assert_eq!(resolve("No such literal anywhere", None), Resolved::Unknown);
    assert_eq!(resolve("Friends", None), Resolved::One("Friends"));
    let Some(turkish) = every_catalog("tr") else {
        return;
    };
    // "Friends" is four keys of three catalogs that Turkish translates alike.
    assert_eq!(keys_of("Friends").count(), 4);
    assert_eq!(
        resolve("Friends", Some(turkish)),
        Resolved::One("Arkadaşlar")
    );
    // "Preview" is several keys; Turkish has "Önizleme" for most and "Ön İzleme" for some.
    assert!(keys_of("Preview").count() >= 15);
    assert_eq!(
        resolve("Preview", Some(turkish)),
        Resolved::Ambiguous("Önizleme")
    );
}

#[test]
fn system_languages_match_like_module_226536() {
    let available = [
        "en-US", "en-GB", "zh-CN", "zh-TW", "es-ES", "es-419", "no", "pt-BR", "de",
    ];
    assert_eq!(match_locale("de-AT", &available, "en-US"), "de");
    assert_eq!(match_locale("es", &available, "en-US"), "es-ES");
    assert_eq!(match_locale("nb", &available, "en-US"), "no");
    assert_eq!(match_locale("zh-Hant-HK", &available, "en-US"), "zh-TW");
    assert_eq!(match_locale("zh-HK", &available, "en-US"), "zh-CN");
    assert_eq!(match_locale("pt-PT", &available, "en-US"), "pt-BR");
    assert_eq!(match_locale("en-AU", &available, "en-US"), "en-US");
    assert_eq!(match_locale("xx", &available, "en-US"), "en-US");
}

#[test]
fn the_chunk_of_a_locale_holds_its_dumped_catalog() {
    let file = chunk_files("tr").next().unwrap();
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../design/snapshot/assets")
        .join(file);
    let (Ok(source), Some(dumped)) = (std::fs::read_to_string(&path), dump("tr")) else {
        return;
    };
    let json = catalog_json(&source).unwrap();
    let read: serde_json::Value = serde_json::from_str(&json).unwrap();
    let dumped: serde_json::Value = serde_json::from_str(&dumped).unwrap();
    assert_eq!(read, dumped);
}

/// The one test that moves the global locale, so no other test sees it change.
#[test]
fn the_current_locale_switches_and_falls_back() {
    assert_eq!(locale(), "en-US");
    assert_eq!(t("cduTBL"), "User Settings");
    assert_eq!(tr("User Settings"), "User Settings");
    // A key no catalog has reads as nothing, whichever way it is looked up.
    assert_eq!(t("no-such-key"), "");
    assert_eq!(format("no-such-key", &[]), "");
    assert_eq!(string("no-such-key"), "");
    assert!(format_runs("no-such-key", &[]).is_empty());
    assert!(paragraph_runs("no-such-key", &[]).is_empty());
    assert!(!has_key("no-such-key"));
    assert_eq!(en_us_text("no-such-key"), None);
    // A switch to a locale with a small catalog of its own: its messages, then en-US for what it lacks or holds in
    // another shape, then en-US again after switching back.
    let japanese = message_key("ja");
    let japanese_in_english = en_us_text(&japanese).unwrap();
    let before = generation();
    assert!(set_locale("fr"));
    assert_eq!(locale(), "fr");
    assert!(generation() > before);
    assert_eq!(t("cduTBL"), "User Settings", "not installed yet");
    let french = format!(
        r#"{{"cduTBL": ["Paramètres utilisateur"], "u2qHzE": ["Ajouté ", [1, "name"], "."], "{japanese}": 5}}"#
    );
    install("fr", &[&french]).unwrap();
    assert!(is_loaded("fr"));
    assert_eq!(t("cduTBL"), "Paramètres utilisateur");
    assert_eq!(t!("u2qHzE", name = "Ann"), "Ajouté Ann.");
    assert_eq!(t(&japanese), japanese_in_english);
    assert_eq!(t_in("fr", &japanese), None);
    assert_eq!(t_in("fr", "cduTBL"), Some("Paramètres utilisateur"));
    assert_eq!(t("no-such-key"), "");
    assert!(set_locale("en-US"));
    assert_eq!(t("cduTBL"), "User Settings");
    assert!(set_locale("fr"));
    assert_eq!(t("cduTBL"), "Paramètres utilisateur", "kept after a switch");
    assert!(set_locale("en-US"));
    let Some(json) = dump("de") else { return };
    let before = generation();
    assert!(set_locale("de"));
    assert!(generation() > before);
    // Not installed yet: en-US shows, as the official loader's fallback does while the chunk loads.
    assert_eq!(tr("User Settings"), "User Settings");
    install("de", &[&json]).unwrap();
    assert_eq!(tr("User Settings"), "Benutzereinstellungen");
    assert_eq!(t("cduTBL"), "Benutzereinstellungen");
    assert_eq!(
        t!("u2qHzE", name = "Ann", count = 2),
        "Ann hinzugefügt. 2 Empfänger ausgewählt."
    );
    assert_eq!(number(1234.5), "1.234,5");
    assert_eq!(localized_locale_name("de"), "Deutsch");
    // A key the locale lacks comes from en-US.
    let mut missing = None;
    en_us().each_message(|key, message| {
        if missing.is_none()
            && let Some(text) = &message.text
            && catalog("de").unwrap().get(key).is_none()
        {
            missing = Some((key.to_owned(), text.clone()));
        }
    });
    let missing = missing.unwrap();
    assert_eq!(t(&missing.0), &*missing.1);
    assert!(!set_locale("de"));
    assert!(set_locale("xx-unknown"));
    assert_eq!(locale(), "en-US");
    assert_eq!(tr("User Settings"), "User Settings");
}

#[test]
fn numbers_follow_the_locale_like_intl_number_format() {
    let at = |locale: &str, value| locale_data::formatters(locale).number(value, None);
    assert_eq!(at("en-US", 1234567.891), "1,234,567.891");
    assert_eq!(at("en-US", 0.12345), "0.123");
    assert_eq!(at("en-US", 2.5), "2.5");
    assert_eq!(at("de", 1234.5), "1.234,5");
    assert_eq!(at("fr", 1234.5), "1\u{202f}234,5");
    assert_eq!(at("no", 1234.5), "1\u{a0}234,5");
    assert_eq!(at("hi", 1234567.0), "12,34,567");
    assert_eq!(at("es-ES", 1234.0), "1234");
    assert_eq!(at("es-ES", 12345.0), "12.345");
    assert_eq!(at("ja", 1234.0), "1,234");
    // Plural categories of locales the catalogs use beyond one/other.
    let category =
        |locale: &str, value| locale_data::formatters(locale).plural_category(value, false);
    assert_eq!(category("lt", 2.0), "few");
    assert_eq!(category("lt", 0.5), "many");
    assert_eq!(category("uk", 11.0), "many");
    assert_eq!(category("hr", 23.0), "few");
    assert_eq!(category("ja", 1.0), "other");
    assert_eq!(category("fr", 0.0), "one");
}

/// "{count}+ new messages since {timestamp, time, short} on {timestamp, date, long}" (`tHqbtg`): one value, its time
/// in the Time node and its date in the Date node.
#[test]
fn a_moment_prints_its_time_and_its_date_where_the_message_asks() {
    let when = Arg::When {
        date: "November 8, 2026".into(),
        time: "7:36 AM".into(),
    };
    let text = format("tHqbtg", &[("count", Arg::Num(50.0)), ("timestamp", when)]);
    assert_eq!(text, "50+ new messages since 7:36 AM on November 8, 2026");
}

/// "**{a}** and **{b}** are typing..." (`rB0CUa`): the names in bold runs, the rest plain.
#[test]
fn runs_keep_the_bold_names_apart() {
    let runs = format_runs("rB0CUa", &[("a", Arg::from("Ann")), ("b", Arg::from("Bo"))]);
    let shown: Vec<(&str, Option<&str>)> = runs
        .iter()
        .map(|(text, tag)| (text.as_str(), tag.as_deref()))
        .collect();
    assert_eq!(
        shown,
        [
            ("Ann", Some("$b")),
            (" and ", None),
            ("Bo", Some("$b")),
            (" are typing...", None)
        ]
    );
}

/// "{emojiName} reacted by {a} and <$link>{n, plural, one {1 other} other {# others}}</$link>" (`dgtYDJ`): the link
/// inside the plural keeps its run, and `#` prints the count.
#[test]
fn runs_keep_a_tag_inside_a_plural_option() {
    let shown = |n: f64| -> Vec<(String, Option<String>)> {
        format_runs(
            "dgtYDJ",
            &[
                ("emojiName", Arg::from(":joy:")),
                ("a", Arg::from("Ann")),
                ("n", Arg::Num(n)),
            ],
        )
        .into_iter()
        .map(|(text, tag)| (text, tag.map(String::from)))
        .collect()
    };
    let link = |text: &str| (text.to_owned(), Some("$link".to_owned()));
    let plain = |text: &str| (text.to_owned(), None);
    assert_eq!(
        shown(1.),
        [plain(":joy: reacted by Ann and "), link("1 other")]
    );
    assert_eq!(
        shown(12.),
        [plain(":joy: reacted by Ann and "), link("12 others")]
    );
}

/// moment's `humanize()`: its rounding and thresholds, and the words of the moment locales (functions included).
#[test]
fn durations_humanize_in_the_moment_locales() {
    let minute = 60_000;
    let hour = 60 * minute;
    let day = 24 * hour;
    assert_eq!(humanize_in("en-US", 10_000, false), "a few seconds");
    assert_eq!(humanize_in("en-US", 60_000, false), "a minute");
    assert_eq!(humanize_in("en-US", 89_000, false), "a minute");
    assert_eq!(humanize_in("en-US", 120_000, false), "2 minutes");
    assert_eq!(humanize_in("en-US", 44 * minute, false), "44 minutes");
    assert_eq!(humanize_in("en-US", 45 * minute, false), "an hour");
    assert_eq!(humanize_in("en-US", 3 * hour, false), "3 hours");
    assert_eq!(humanize_in("en-US", 30 * hour, false), "a day");
    assert_eq!(humanize_in("en-US", 25 * day, false), "25 days");
    assert_eq!(humanize_in("en-US", 26 * day, false), "a month");
    assert_eq!(humanize_in("en-US", 100 * day, false), "3 months");
    assert_eq!(humanize_in("en-US", 400 * day, false), "a year");
    assert_eq!(humanize_in("en-US", 800 * day, false), "2 years");
    assert_eq!(humanize_in("en-US", -day, true), "a day ago");
    assert_eq!(humanize_in("en-US", 3 * hour, true), "in 3 hours");
    assert_eq!(humanize_in("tr", 120_000, false), "2 dakika");
    assert_eq!(humanize_in("tr", 10_000, false), "birkaç saniye");
    assert_eq!(humanize_in("tr", -day, true), "bir gün önce");
    assert_eq!(humanize_in("de", 30 * hour, false), "ein Tag");
    assert_eq!(humanize_in("de", -30 * hour, true), "vor einem Tag");
    assert_eq!(humanize_in("ru", 2 * minute, false), "2 минуты");
    assert_eq!(humanize_in("ru", 5 * minute, true), "через 5 минут");
    assert_eq!(humanize_in("ru", -21 * hour, true), "21 час назад");
    assert_eq!(humanize_in("pl", 22 * minute, false), "22 minuty");
    assert_eq!(humanize_in("pl", 12 * minute, false), "12 minut");
    assert_eq!(humanize_in("cs", -3 * hour, true), "před 3 hodinami");
    assert_eq!(humanize_in("fi", 3 * hour, false), "kolmen tunnin");
    assert_eq!(humanize_in("fi", -3 * hour, true), "kolme tuntia sitten");
    assert_eq!(humanize_in("lt", -12 * minute, true), "prieš 12 minučių");
    assert_eq!(humanize_in("ro", 20 * minute, false), "20 de minute");
    assert_eq!(humanize_in("hu", -2 * day, true), "2 napja");
    assert_eq!(humanize_in("uk", hour, false), "годину");
    assert_eq!(humanize_in("hi", 3 * hour, false), "३ घंटे");
    assert_eq!(humanize_in("id", 3 * hour, false), "3 hours");
}

/// A text in parts is found as the one message with its `$link` (`LJzl+0`); a lone link is no tagged message.
#[test]
fn parts_find_their_whole_message() {
    use crate::parts::{Style, key_of};
    let text = [
        (
            "Due to system permissions, keybinds won't work during gameplay. To enable, install Discord System Helper. ",
            Style::Plain,
        ),
        ("Learn more", Style::Link),
    ];
    assert_eq!(key_of(&text), Some("LJzl+0"));
    assert_eq!(key_of(&[("Learn more", Style::Plain)]), None);
}

/// "<$p>Cancellation will take effect ... on <$b>{date}</>, ...</><$p>You can restart ...</>" (`X7i9D8`): one list of
/// runs per paragraph, the date bold inside the first.
#[test]
fn paragraphs_split_at_their_p_tags() {
    let when = Arg::When {
        date: "Dec 2, 2026".into(),
        time: String::new().into(),
    };
    let paragraphs = paragraph_runs("X7i9D8", &[("date", when)]);
    assert_eq!(paragraphs.len(), 2);
    assert_eq!(
        paragraphs[0][1],
        ("Dec 2, 2026".to_owned(), Some("$b".into()))
    );
    assert_eq!(
        paragraphs[1][0].0,
        "You can restart your subscription anytime."
    );
    assert_eq!(paragraph_runs("FClXh9", &[]).len(), 1);
}

/// The en-US catalog parses a message only when it is looked up, and what it parses is what a parse of the whole JSON
/// gives, key for key: the same nodes, the same text, and no message for a value of another shape.
#[test]
fn messages_parse_on_first_lookup_as_the_whole_catalog_would() {
    let json = EN_US_JSON;
    let lazy = Catalog::parse(DEFAULT_LOCALE, &[json]).unwrap();
    assert_eq!(lazy.parsed_count(), 0);
    assert!(lazy.get("no-such-key").is_none());
    assert_eq!(lazy.parsed_count(), 0);
    assert_eq!(
        lazy.get("cduTBL")
            .and_then(|message| message.text.as_deref()),
        Some("User Settings")
    );
    assert_eq!(lazy.parsed_count(), 1);
    // A pass over every message keeps nothing parsed.
    let mut seen = 0;
    lazy.each_message(|_, _| seen += 1);
    assert_eq!(lazy.parsed_count(), 1);
    let formatters = locale_data::formatters(DEFAULT_LOCALE);
    let whole: serde_json::Value = serde_json::from_str(json).unwrap();
    let whole = whole.as_object().unwrap();
    let mut messages = 0;
    for (key, value) in whole {
        let eager = ast::parse(value);
        let found = lazy.get(key);
        assert_eq!(found.is_some(), eager.is_some(), "{key}");
        if let (Some(found), Some(nodes)) = (found, eager) {
            messages += 1;
            let text = ast::needs_no_values(&nodes).then(|| format::plain(&nodes, &[], formatters));
            assert_eq!(found.nodes, nodes, "{key}");
            assert_eq!(found.text.as_deref(), text.as_deref(), "{key}");
        }
    }
    assert_eq!(seen, messages);
    assert_eq!(lazy.parsed_count(), whole.len());
}

/// Catalogs merged from several JSONs: a key given again takes the later value that is a message, keys with escapes
/// are found, and a JSON that is not an object is refused.
#[test]
fn merged_catalogs_keep_the_last_message_of_a_key() {
    let catalog = Catalog::parse(
        DEFAULT_LOCALE,
        &[
            r#"{"a": ["first"], "b": ["kept"], "c\u0041": ["escaped"]}"#,
            r#"{"a": ["second"], "b": 5}"#,
        ],
    )
    .unwrap();
    let text = |key: &str| catalog.get(key).and_then(|message| message.text.as_deref());
    assert_eq!(text("a"), Some("second"));
    assert_eq!(text("b"), Some("kept"));
    assert_eq!(text("cA"), Some("escaped"));
    let mut keys = Vec::new();
    catalog.each_message(|key, _| keys.push(key.to_owned()));
    assert_eq!(keys, ["b", "cA", "a"]);
    assert!(Catalog::parse(DEFAULT_LOCALE, &["[1, 2]"]).is_err());
    assert!(Catalog::parse(DEFAULT_LOCALE, &["{\"a\": "]).is_err());
}

#[test]
fn catalog_entry_stays_compact() {
    assert_eq!(std::mem::size_of::<Entry>(), 12);
    assert!(en_us().overflow.is_empty());
}

#[test]
fn baked_en_us_entries_match_runtime_parse() {
    let baked = en_us();
    assert!(matches!(baked.entries, Cow::Borrowed(_)));
    assert!(matches!(baked.sources, Cow::Borrowed(_)));
    let runtime =
        Catalog::from_static(DEFAULT_LOCALE, vec![EN_US_JSON]).expect("runtime en-US parses");
    assert!(runtime.overflow.is_empty());
    assert!(!baked.entries.is_empty());
    assert_eq!(baked.entries.as_ref(), runtime.entries.as_ref());
}

/// `text-transform: uppercase` follows the root `lang`: a Turkish `i` keeps its dot, other locales use the default
/// mapping.
#[test]
fn uppercase_keeps_the_turkish_dotted_i() {
    assert_eq!(
        uppercase_in("tr", "Nitro ile Bir Dünya Dolusu Avantajın Kilidini Aç"),
        "NİTRO İLE BİR DÜNYA DOLUSU AVANTAJIN KİLİDİNİ AÇ"
    );
    assert_eq!(uppercase_in("en-US", "Unlock a World"), "UNLOCK A WORLD");
    assert_eq!(uppercase_in("de", "Straße"), "STRASSE");
}

/// A text composed in code around values is found by its words; a literal message has no skeleton.
#[test]
fn template_skeletons_name_their_message() {
    let hole = TEMPLATE_HOLE;
    let key = template_key(&format!("Cooldown until {hole}")).expect("a templated message");
    assert!(en_us_text(key).is_none(), "{key} takes a value");
    assert!(template_key(&format!("Settings{hole}")).is_none());
    assert!(template_key("Settings").is_none());
}
