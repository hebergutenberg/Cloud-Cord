//! Every built-in plugin and its settings. The ids and setting keys are the original plugins' own, so an Equicord
//! backup imports as it is (`backup.rs`); labels and descriptions are ours.

use serde_json::Value;

/// A constant setting value: what a select option or a default holds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Lit {
    Str(&'static str),
    /// A number option (the original's enum values, as AnonymiseFileNames' `method`).
    Int(i64),
    /// A true/false option (USRBG's `nitroFirst`).
    Bool(bool),
}

impl Lit {
    pub(crate) fn to_value(self) -> Value {
        match self {
            Lit::Str(text) => Value::from(text),
            Lit::Int(number) => Value::from(number),
            Lit::Bool(on) => Value::from(on),
        }
    }

    pub(crate) fn matches(self, value: &Value) -> bool {
        match self {
            Lit::Str(text) => value.as_str() == Some(text),
            Lit::Int(number) => value.as_f64() == Some(number as f64),
            Lit::Bool(on) => value.as_bool() == Some(on),
        }
    }
}

/// One field of a record inside [`Kind::List`].
#[derive(Clone, Copy, Debug)]
pub(crate) enum ListFieldKind {
    Text {
        default: &'static str,
        max_len: usize,
        placeholder: &'static str,
    },
    Select {
        options: &'static [(&'static str, Lit)],
        default: usize,
    },
    Switch {
        default: bool,
    },
}

impl ListFieldKind {
    pub(crate) fn default_value(self) -> Value {
        match self {
            ListFieldKind::Text { default, .. } => Value::from(default),
            ListFieldKind::Select { options, default } => options[default].1.to_value(),
            ListFieldKind::Switch { default } => Value::Bool(default),
        }
    }

    #[cfg_attr(not(any(test, feature = "capture")), allow(dead_code))]
    pub(crate) fn scrambled(self) -> Value {
        match self {
            ListFieldKind::Text { default, .. } => Value::from(format!("{default}x")),
            ListFieldKind::Select { options, default } => {
                let other = if default + 1 < options.len() {
                    options.len() - 1
                } else {
                    0
                };
                options[other].1.to_value()
            }
            ListFieldKind::Switch { default } => Value::Bool(!default),
        }
    }

    pub(crate) fn normalize(self, value: &Value) -> Option<Value> {
        match self {
            ListFieldKind::Text { max_len, .. } => value
                .as_str()
                .map(|text| Value::from(text.chars().take(max_len).collect::<String>())),
            ListFieldKind::Select { options, .. } => options
                .iter()
                .find(|(_, lit)| lit.matches(value))
                .map(|(_, lit)| lit.to_value()),
            ListFieldKind::Switch { .. } => value.as_bool().map(Value::Bool),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ListField {
    pub key: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub kind: ListFieldKind,
}

/// Builds a record object from `fields`, taking overrides from `preset` where named.
pub(crate) fn default_list_row(
    fields: &[ListField],
    preset: &[(&str, Lit)],
) -> serde_json::Map<String, Value> {
    fields
        .iter()
        .map(|field| {
            let value = preset
                .iter()
                .find(|(key, _)| *key == field.key)
                .map_or_else(|| field.kind.default_value(), |(_, lit)| lit.to_value());
            (field.key.to_owned(), value)
        })
        .collect()
}

fn normalize_list_row(
    fields: &[ListField],
    object: &serde_json::Map<String, Value>,
    preset: &[(&str, Lit)],
) -> Option<Value> {
    let mut out = serde_json::Map::new();
    for field in fields {
        let value = match object.get(field.key) {
            Some(value) if !value.is_null() => field.kind.normalize(value)?,
            _ => preset
                .iter()
                .find(|(key, _)| *key == field.key)
                .map_or_else(|| field.kind.default_value(), |(_, lit)| lit.to_value()),
        };
        out.insert(field.key.to_owned(), value);
    }
    Some(Value::Object(out))
}

#[derive(Debug)]
pub(crate) enum Kind {
    Switch {
        default: bool,
    },
    /// A number between `min` and `max`, moved in `step`s.
    Number {
        default: f64,
        min: f64,
        max: f64,
        step: f64,
    },
    /// One of `options`: the label shown and the value stored.
    Select {
        options: &'static [(&'static str, Lit)],
        default: usize,
    },
    /// Free text of at most `max_len` characters.
    Text {
        default: &'static str,
        max_len: usize,
    },
    /// A JSON list of records, each following `fields`.
    List {
        fields: &'static [ListField],
        /// Preset rows when the list starts populated (empty for user-authored lists).
        defaults: &'static [&'static [(&'static str, Lit)]],
        /// Whether the editor keeps an empty row last with a delete button per row.
        trailing_empty: bool,
        /// When set, an Equicord backup object `{ key: { ... } }` normalizes into a list with `key` under this field.
        object_key: Option<&'static str>,
    },
}

#[derive(Debug)]
pub(crate) struct Setting {
    /// The original plugin's settings key.
    pub key: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub kind: Kind,
}

impl Setting {
    pub(crate) fn default_value(&self) -> Value {
        match &self.kind {
            Kind::Switch { default } => Value::Bool(*default),
            Kind::Number { default, .. } => number_value(*default),
            Kind::Select { options, default } => options[*default].1.to_value(),
            Kind::Text { default, .. } => Value::from(*default),
            Kind::List {
                fields, defaults, ..
            } => Value::Array(
                defaults
                    .iter()
                    .map(|preset| Value::Object(default_list_row(fields, preset)))
                    .collect(),
            ),
        }
    }

    /// A valid value that is not the default (the other side of a switch, the far end of a range, another option):
    /// the plugins-off check turns every setting to it.
    #[cfg_attr(not(any(test, feature = "capture")), allow(dead_code))]
    pub(crate) fn scrambled(&self) -> Value {
        match &self.kind {
            Kind::Switch { default } => Value::Bool(!*default),
            Kind::Number {
                default, min, max, ..
            } => number_value(if *default == *max { *min } else { *max }),
            Kind::Select { options, default } => {
                let other = if *default + 1 < options.len() {
                    options.len() - 1
                } else {
                    0
                };
                options[other].1.to_value()
            }
            Kind::Text { default, .. } => Value::from(format!("{default}x")),
            Kind::List {
                fields,
                defaults,
                object_key,
                ..
            } => {
                if defaults.is_empty() {
                    let row: serde_json::Map<String, Value> = fields
                        .iter()
                        .map(|field| (field.key.to_owned(), field.kind.scrambled()))
                        .collect();
                    return Value::Array(vec![Value::Object(row)]);
                }
                let rows = defaults
                    .iter()
                    .map(|preset| {
                        let row: serde_json::Map<String, Value> = fields
                            .iter()
                            .map(|field| {
                                let preset_lit = preset
                                    .iter()
                                    .find(|(key, _)| *key == field.key)
                                    .map(|(_, lit)| *lit);
                                let value = if Some(field.key) == *object_key {
                                    preset_lit
                                        .map_or_else(|| field.kind.default_value(), Lit::to_value)
                                } else {
                                    match (field.kind, preset_lit) {
                                        (
                                            ListFieldKind::Text { max_len, .. },
                                            Some(Lit::Str(s)),
                                        ) => {
                                            let next: String =
                                                format!("{s}x").chars().take(max_len).collect();
                                            Value::from(next)
                                        }
                                        _ => field.kind.scrambled(),
                                    }
                                };
                                (field.key.to_owned(), value)
                            })
                            .collect();
                        Value::Object(row)
                    })
                    .collect();
                Value::Array(rows)
            }
        }
    }

    /// The value as the setting keeps it: a number clamped into its range and put on its step, an option that
    /// exists. `None` when the value cannot be this setting's.
    pub(crate) fn normalize(&self, value: &Value) -> Option<Value> {
        match &self.kind {
            Kind::Switch { .. } => value.as_bool().map(Value::Bool),
            Kind::Number { min, max, step, .. } => {
                let number = value.as_f64().filter(|number| number.is_finite())?;
                let stepped = if *step > 0. {
                    min + ((number - min) / step).round() * step
                } else {
                    number
                };
                Some(number_value(stepped.clamp(*min, *max)))
            }
            Kind::Select { options, .. } => options
                .iter()
                .find(|(_, lit)| lit.matches(value))
                .map(|(_, lit)| lit.to_value()),
            Kind::Text { max_len, .. } => value
                .as_str()
                .map(|text| Value::from(text.chars().take(*max_len).collect::<String>())),
            Kind::List {
                fields,
                defaults,
                object_key,
                ..
            } => {
                if let Some(items) = value.as_array() {
                    let mut out = Vec::with_capacity(items.len());
                    for item in items {
                        let object = item.as_object()?;
                        out.push(normalize_list_row(fields, object, &[])?);
                    }
                    return Some(Value::Array(out));
                }
                if let (Some(key_name), Some(map)) = (*object_key, value.as_object()) {
                    let all_objects = map.values().all(Value::is_object);
                    let all_bools = map.values().all(Value::is_boolean)
                        && fields.iter().any(|field| field.key == "enabled");
                    if !all_objects && !all_bools {
                        return None;
                    }
                    let as_entry = |entry: &Value| -> Option<serde_json::Map<String, Value>> {
                        if let Some(obj) = entry.as_object() {
                            Some(obj.clone())
                        } else if let Some(on) = entry.as_bool() {
                            let mut obj = serde_json::Map::new();
                            obj.insert("enabled".to_owned(), Value::Bool(on));
                            Some(obj)
                        } else {
                            None
                        }
                    };
                    if defaults.is_empty() {
                        let mut keys: Vec<&String> = map.keys().collect();
                        keys.sort();
                        let mut out = Vec::with_capacity(keys.len());
                        for key in keys {
                            let mut merged = as_entry(&map[key])?;
                            merged.insert(key_name.to_owned(), Value::from(key.as_str()));
                            out.push(normalize_list_row(fields, &merged, &[])?);
                        }
                        return Some(Value::Array(out));
                    }
                    let mut out = Vec::with_capacity(defaults.len());
                    for preset in *defaults {
                        let preset_key = preset.iter().find(|(key, _)| *key == key_name).and_then(
                            |(_, lit)| match lit {
                                Lit::Str(s) => Some(*s),
                                _ => None,
                            },
                        )?;
                        let row = match map.get(preset_key).and_then(as_entry) {
                            Some(entry) => normalize_list_row(fields, &entry, preset)?,
                            None => Value::Object(default_list_row(fields, preset)),
                        };
                        out.push(row);
                    }
                    return Some(Value::Array(out));
                }
                None
            }
        }
    }
}

/// Whole numbers are kept as integers, as the original settings store them.
fn number_value(number: f64) -> Value {
    if number.fract() == 0. && number.abs() < 1e15 {
        Value::from(number as i64)
    } else {
        Value::from(number)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    Vencord,
    Equicord,
}

impl Origin {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Origin::Vencord => "Vencord",
            Origin::Equicord => "Equicord",
        }
    }
}

#[derive(Debug)]
pub(crate) struct Def {
    /// The original plugin's name, which is also its key in an Equicord backup.
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub origin: Origin,
    /// Where the original lives in its repository.
    pub source: &'static str,
    /// Who the original credits (its `authors`), for the plugin's card.
    pub authors: &'static [&'static str],
    /// On before the user ever touched its switch.
    pub default_on: bool,
    pub settings: &'static [Setting],
}

impl Def {
    pub(crate) fn setting(&self, key: &str) -> Option<&'static Setting> {
        self.settings.iter().find(|setting| setting.key == key)
    }
}

pub(crate) fn def(id: &str) -> Option<&'static Def> {
    static BY_ID: std::sync::OnceLock<std::collections::HashMap<&'static str, &'static Def>> =
        std::sync::OnceLock::new();
    let map = BY_ID.get_or_init(|| DEFS.iter().map(|def| (def.id, def)).collect());
    map.get(id).copied()
}

const RPC_ACTIVITY_TYPES: &[(&str, Lit)] = &[
    ("Keep original", Lit::Int(-1)),
    ("Playing", Lit::Int(0)),
    ("Streaming", Lit::Int(1)),
    ("Listening", Lit::Int(2)),
    ("Watching", Lit::Int(3)),
    ("Competing", Lit::Int(5)),
];

const SONG_LINK_FIELDS: &[ListField] = &[
    ListField {
        key: "service",
        label: "Service Key",
        description: "SongLink platform key",
        kind: ListFieldKind::Text {
            default: "spotify",
            max_len: 32,
            placeholder: "spotify",
        },
    },
    ListField {
        key: "enabled",
        label: "Enabled",
        description: "Show this streaming link",
        kind: ListFieldKind::Switch { default: true },
    },
    ListField {
        key: "openInNative",
        label: "Open in App",
        description: "Prefer native app URI when available",
        kind: ListFieldKind::Switch { default: false },
    },
];

const RPC_EDITOR_FIELDS: &[ListField] = &[
    ListField {
        key: "appId",
        label: "App ID or Name",
        description: "Application ID, activity name, or * for any",
        kind: ListFieldKind::Text {
            default: "",
            max_len: 128,
            placeholder: "Application ID or Name",
        },
    },
    ListField {
        key: "enabled",
        label: "Enabled",
        description: "Apply this rule",
        kind: ListFieldKind::Switch { default: true },
    },
    ListField {
        key: "newActivityType",
        label: "Activity Type",
        description: "Override the activity type",
        kind: ListFieldKind::Select {
            options: RPC_ACTIVITY_TYPES,
            default: 0,
        },
    },
    ListField {
        key: "newName",
        label: "Name",
        description: "Replacement name (:name:, or null to clear)",
        kind: ListFieldKind::Text {
            default: "",
            max_len: 128,
            placeholder: ":name:",
        },
    },
    ListField {
        key: "newDetails",
        label: "Details",
        description: "Replacement details (:details:, or null to clear)",
        kind: ListFieldKind::Text {
            default: "",
            max_len: 128,
            placeholder: ":details:",
        },
    },
    ListField {
        key: "newState",
        label: "State",
        description: "Replacement state (:state:, or null to clear)",
        kind: ListFieldKind::Text {
            default: "",
            max_len: 128,
            placeholder: ":state:",
        },
    },
    ListField {
        key: "newLargeImageUrl",
        label: "Large Image",
        description: "Large image URL or asset key",
        kind: ListFieldKind::Text {
            default: "",
            max_len: 512,
            placeholder: ":large_image:",
        },
    },
    ListField {
        key: "newLargeImageText",
        label: "Large Image Text",
        description: "Tooltip text for the large image",
        kind: ListFieldKind::Text {
            default: "",
            max_len: 128,
            placeholder: ":large_text:",
        },
    },
    ListField {
        key: "newSmallImageUrl",
        label: "Small Image",
        description: "Small image URL or asset key",
        kind: ListFieldKind::Text {
            default: "",
            max_len: 512,
            placeholder: ":small_image:",
        },
    },
    ListField {
        key: "newSmallImageText",
        label: "Small Image Text",
        description: "Tooltip text for the small image",
        kind: ListFieldKind::Text {
            default: "",
            max_len: 128,
            placeholder: ":small_text:",
        },
    },
    ListField {
        key: "newStreamUrl",
        label: "Stream URL",
        description: "Streaming link when Activity Type is Streaming",
        kind: ListFieldKind::Text {
            default: "",
            max_len: 512,
            placeholder: "https://twitch.tv/...",
        },
    },
    ListField {
        key: "disableAssets",
        label: "Disable Assets",
        description: "Strip activity images",
        kind: ListFieldKind::Switch { default: false },
    },
    ListField {
        key: "disableTimestamps",
        label: "Disable Timestamps",
        description: "Strip activity elapsed timestamps",
        kind: ListFieldKind::Switch { default: false },
    },
];

const GHOSTED_INACTIVE_TIMES: &[(&str, Lit)] = &[
    ("Never expire", Lit::Int(0)),
    ("1 Day", Lit::Int(86_400_000)),
    ("3 Days", Lit::Int(259_200_000)),
    ("1 Week", Lit::Int(604_800_000)),
    ("1 Month", Lit::Int(2_592_000_000)),
];

const VOICE_LOG_AUDIO_TYPES: &[(&str, Lit)] = &[
    ("OGG (.ogg)", Lit::Str(".ogg")),
    ("MP3 (.mp3)", Lit::Str(".mp3")),
    ("WAV (.wav)", Lit::Str(".wav")),
];

const MUSIC_CONTROLS_LANGUAGES: &[(&str, Lit)] = &[
    ("Detect language", Lit::Str("auto")),
    ("Afrikaans", Lit::Str("af")),
    ("Albanian", Lit::Str("sq")),
    ("Amharic", Lit::Str("am")),
    ("Arabic", Lit::Str("ar")),
    ("Armenian", Lit::Str("hy")),
    ("Assamese", Lit::Str("as")),
    ("Aymara", Lit::Str("ay")),
    ("Azerbaijani", Lit::Str("az")),
    ("Bambara", Lit::Str("bm")),
    ("Basque", Lit::Str("eu")),
    ("Belarusian", Lit::Str("be")),
    ("Bengali", Lit::Str("bn")),
    ("Bhojpuri", Lit::Str("bho")),
    ("Bosnian", Lit::Str("bs")),
    ("Bulgarian", Lit::Str("bg")),
    ("Catalan", Lit::Str("ca")),
    ("Cebuano", Lit::Str("ceb")),
    ("Chichewa", Lit::Str("ny")),
    ("Chinese (Simplified)", Lit::Str("zh-CN")),
    ("Chinese (Traditional)", Lit::Str("zh-TW")),
    ("Corsican", Lit::Str("co")),
    ("Croatian", Lit::Str("hr")),
    ("Czech", Lit::Str("cs")),
    ("Danish", Lit::Str("da")),
    ("Dhivehi", Lit::Str("dv")),
    ("Dogri", Lit::Str("doi")),
    ("Dutch", Lit::Str("nl")),
    ("English", Lit::Str("en")),
    ("Esperanto", Lit::Str("eo")),
    ("Estonian", Lit::Str("et")),
    ("Ewe", Lit::Str("ee")),
    ("Filipino", Lit::Str("tl")),
    ("Finnish", Lit::Str("fi")),
    ("French", Lit::Str("fr")),
    ("Frisian", Lit::Str("fy")),
    ("Galician", Lit::Str("gl")),
    ("Georgian", Lit::Str("ka")),
    ("German", Lit::Str("de")),
    ("Greek", Lit::Str("el")),
    ("Guarani", Lit::Str("gn")),
    ("Gujarati", Lit::Str("gu")),
    ("Haitian Creole", Lit::Str("ht")),
    ("Hausa", Lit::Str("ha")),
    ("Hawaiian", Lit::Str("haw")),
    ("Hebrew", Lit::Str("iw")),
    ("Hindi", Lit::Str("hi")),
    ("Hmong", Lit::Str("hmn")),
    ("Hungarian", Lit::Str("hu")),
    ("Icelandic", Lit::Str("is")),
    ("Igbo", Lit::Str("ig")),
    ("Ilocano", Lit::Str("ilo")),
    ("Indonesian", Lit::Str("id")),
    ("Irish", Lit::Str("ga")),
    ("Italian", Lit::Str("it")),
    ("Japanese", Lit::Str("ja")),
    ("Javanese", Lit::Str("jw")),
    ("Kannada", Lit::Str("kn")),
    ("Kazakh", Lit::Str("kk")),
    ("Khmer", Lit::Str("km")),
    ("Kinyarwanda", Lit::Str("rw")),
    ("Konkani", Lit::Str("gom")),
    ("Korean", Lit::Str("ko")),
    ("Krio", Lit::Str("kri")),
    ("Kurdish (Kurmanji)", Lit::Str("ku")),
    ("Kurdish (Sorani)", Lit::Str("ckb")),
    ("Kyrgyz", Lit::Str("ky")),
    ("Lao", Lit::Str("lo")),
    ("Latin", Lit::Str("la")),
    ("Latvian", Lit::Str("lv")),
    ("Lingala", Lit::Str("ln")),
    ("Lithuanian", Lit::Str("lt")),
    ("Luganda", Lit::Str("lg")),
    ("Luxembourgish", Lit::Str("lb")),
    ("Macedonian", Lit::Str("mk")),
    ("Maithili", Lit::Str("mai")),
    ("Malagasy", Lit::Str("mg")),
    ("Malay", Lit::Str("ms")),
    ("Malayalam", Lit::Str("ml")),
    ("Maltese", Lit::Str("mt")),
    ("Maori", Lit::Str("mi")),
    ("Marathi", Lit::Str("mr")),
    ("Meiteilon (Manipuri)", Lit::Str("mni-Mtei")),
    ("Mizo", Lit::Str("lus")),
    ("Mongolian", Lit::Str("mn")),
    ("Myanmar (Burmese)", Lit::Str("my")),
    ("Nepali", Lit::Str("ne")),
    ("Norwegian", Lit::Str("no")),
    ("Odia (Oriya)", Lit::Str("or")),
    ("Oromo", Lit::Str("om")),
    ("Pashto", Lit::Str("ps")),
    ("Persian", Lit::Str("fa")),
    ("Polish", Lit::Str("pl")),
    ("Portuguese", Lit::Str("pt")),
    ("Punjabi", Lit::Str("pa")),
    ("Quechua", Lit::Str("qu")),
    ("Romanian", Lit::Str("ro")),
    ("Russian", Lit::Str("ru")),
    ("Samoan", Lit::Str("sm")),
    ("Sanskrit", Lit::Str("sa")),
    ("Scots Gaelic", Lit::Str("gd")),
    ("Sepedi", Lit::Str("nso")),
    ("Serbian", Lit::Str("sr")),
    ("Sesotho", Lit::Str("st")),
    ("Shona", Lit::Str("sn")),
    ("Sindhi", Lit::Str("sd")),
    ("Sinhala", Lit::Str("si")),
    ("Slovak", Lit::Str("sk")),
    ("Slovenian", Lit::Str("sl")),
    ("Somali", Lit::Str("so")),
    ("Spanish", Lit::Str("es")),
    ("Sundanese", Lit::Str("su")),
    ("Swahili", Lit::Str("sw")),
    ("Swedish", Lit::Str("sv")),
    ("Tajik", Lit::Str("tg")),
    ("Tamil", Lit::Str("ta")),
    ("Tatar", Lit::Str("tt")),
    ("Telugu", Lit::Str("te")),
    ("Thai", Lit::Str("th")),
    ("Tigrinya", Lit::Str("ti")),
    ("Tsonga", Lit::Str("ts")),
    ("Turkish", Lit::Str("tr")),
    ("Turkmen", Lit::Str("tk")),
    ("Twi", Lit::Str("ak")),
    ("Ukrainian", Lit::Str("uk")),
    ("Urdu", Lit::Str("ur")),
    ("Uyghur", Lit::Str("ug")),
    ("Uzbek", Lit::Str("uz")),
    ("Vietnamese", Lit::Str("vi")),
    ("Welsh", Lit::Str("cy")),
    ("Xhosa", Lit::Str("xh")),
    ("Yiddish", Lit::Str("yi")),
    ("Yoruba", Lit::Str("yo")),
    ("Zulu", Lit::Str("zu")),
];

/// `actions` of the original: single and triple clicks.
const CLICK_ACTIONS: &[(&str, Lit)] = &[
    ("None", Lit::Str("NONE")),
    ("Delete", Lit::Str("DELETE")),
    ("Copy Link", Lit::Str("COPY_LINK")),
    ("Copy ID", Lit::Str("COPY_ID")),
    ("Copy Content", Lit::Str("COPY_CONTENT")),
    ("Copy User ID", Lit::Str("COPY_USER_ID")),
    ("Edit", Lit::Str("EDIT")),
    ("Reply", Lit::Str("REPLY")),
    ("React", Lit::Str("REACT")),
    ("Open Thread", Lit::Str("OPEN_THREAD")),
    ("Open Tab", Lit::Str("OPEN_TAB")),
];

/// `doubleClickOwnActions`.
const DOUBLE_CLICK_OWN_ACTIONS: &[(&str, Lit)] = &[
    ("None", Lit::Str("NONE")),
    ("Delete", Lit::Str("DELETE")),
    ("Reply", Lit::Str("REPLY")),
    ("Edit", Lit::Str("EDIT")),
    ("Quote", Lit::Str("QUOTE")),
    ("Copy Content", Lit::Str("COPY_CONTENT")),
    ("Copy Link", Lit::Str("COPY_LINK")),
    ("Copy ID", Lit::Str("COPY_ID")),
    ("Copy User ID", Lit::Str("COPY_USER_ID")),
    ("React", Lit::Str("REACT")),
    ("Pin", Lit::Str("PIN")),
];

/// `doubleClickOthersActions`.
const DOUBLE_CLICK_OTHERS_ACTIONS: &[(&str, Lit)] = &[
    ("None", Lit::Str("NONE")),
    ("Delete", Lit::Str("DELETE")),
    ("Reply", Lit::Str("REPLY")),
    ("Quote", Lit::Str("QUOTE")),
    ("Copy Content", Lit::Str("COPY_CONTENT")),
    ("Copy Link", Lit::Str("COPY_LINK")),
    ("Copy ID", Lit::Str("COPY_ID")),
    ("Copy User ID", Lit::Str("COPY_USER_ID")),
    ("React", Lit::Str("REACT")),
    ("Pin", Lit::Str("PIN")),
];

/// SilentTyping's `chatIconLeftClickAction`, `...MiddleClickAction` and `...RightClickAction`.
const SILENT_TYPING_CLICKS: &[(&str, Lit)] = &[
    ("Toggle Typing Globally", Lit::Str("global")),
    ("Toggle Typing in Channel", Lit::Str("channel")),
    ("Toggle Typing in Guild", Lit::Str("guild")),
    ("Open Plugin Settings", Lit::Str("settings")),
];

/// `modifiers`.
const MODIFIERS: &[(&str, Lit)] = &[
    ("None", Lit::Str("NONE")),
    ("Shift", Lit::Str("SHIFT")),
    ("Ctrl", Lit::Str("CTRL")),
    ("Alt", Lit::Str("ALT")),
];

/// `singleClickModifiers`: Backspace and Delete first.
const SINGLE_CLICK_MODIFIERS: &[(&str, Lit)] = &[
    ("Backspace", Lit::Str("BACKSPACE")),
    ("Delete", Lit::Str("DELETE")),
    ("None", Lit::Str("NONE")),
    ("Shift", Lit::Str("SHIFT")),
    ("Ctrl", Lit::Str("CTRL")),
    ("Alt", Lit::Str("ALT")),
];

/// A time in milliseconds. The original types it into a box (`OptionType.NUMBER`); here it moves in 50 ms steps.
const fn millis(default: f64) -> Kind {
    Kind::Number {
        default,
        min: 0.,
        max: 5000.,
        step: 50.,
    }
}

/// FakeNitro's `mediaSizes`, as `{size}px`.
const MEDIA_SIZES: &[(&str, Lit)] = &[
    ("16px", Lit::Int(16)),
    ("32px", Lit::Int(32)),
    ("48px", Lit::Int(48)),
    ("56px", Lit::Int(56)),
    ("64px", Lit::Int(64)),
    ("96px", Lit::Int(96)),
    ("128px", Lit::Int(128)),
    ("160px", Lit::Int(160)),
    ("256px", Lit::Int(256)),
    ("512px", Lit::Int(512)),
    ("1024px", Lit::Int(1024)),
];

const RANDOM_VOICE_OPS: &[(&str, Lit)] = &[
    ("More than", Lit::Str("<")),
    ("Less than", Lit::Str(">")),
    ("Equal to", Lit::Str("==")),
];

const CUSTOM_SOUNDPACKS: &[(&str, Lit)] = &[
    ("Discord Default", Lit::Str("")),
    ("Classic", Lit::Str("classic")),
    ("Retro", Lit::Str("retro")),
    ("Bubble", Lit::Str("bop")),
    ("Ducky", Lit::Str("ducky")),
    ("LoFi", Lit::Str("lofi")),
    ("ASMR", Lit::Str("asmr")),
    ("Discodo", Lit::Str("discodo")),
    ("Halloween", Lit::Str("halloween")),
    ("Winter Holiday", Lit::Str("winter_holiday")),
];

/// Settings of the originals that have nothing to act on in the app yet, with why. Every other setting must be read
/// by the code (a test checks both ways), so a setting can never sit in the page doing nothing unnoticed.
pub(crate) const IDLE_SETTINGS: &[(&str, &str, &str)] = &[
    (
        "Questify",
        "disableFriendsListPromo",
        "the Friends Active Now column does not draw game Quest promotion cards in the main app yet",
    ),
    (
        "Questify",
        "disableMembersListPromo",
        "the server Members list does not draw active-Quest icons beside members in the main app yet",
    ),
    (
        "StreamingCodecDisabler",
        "disableVP8Codec",
        "this client offers AV1, H265, and H264 in a voice connection's codec list, so there is no VP8 entry to take out",
    ),
    (
        "StreamingCodecDisabler",
        "disableVP9Codec",
        "this client offers AV1, H265, and H264 in a voice connection's codec list, so there is no VP9 entry to take out",
    ),
    (
        "MoreCommands",
        "uwuEverything",
        "it uwuifies every text node of the interface (a patch of React's element creation); the app's text is drawn          by each view itself and has no single place to pass it through yet",
    ),
    (
        "ImageZoom",
        "nearestNeighbour",
        "the renderer samples pictures smoothly and has no pixelated mode yet, so the lens cannot switch to nearest \
         neighbour",
    ),
    (
        "BetterCommands",
        "autoFillArguments",
        "the app's command flow already asks every option in turn, optional ones too, so there is nothing more to fill",
    ),
    (
        "PinDMs",
        "friendsSidebarGroupDms",
        "it lists pinned group DMs in the friends sidebar's pinned sections, and the app has no friends sidebar yet",
    ),
    (
        "SuperReactionTweaks",
        "unlimitedSuperReactionPlaying",
        "it lifts the cap on super reaction effects playing at once, and the app plays no super reaction effects yet",
    ),
    (
        "SuperReactionTweaks",
        "superReactionPlayingLimit",
        "it caps the super reaction effects playing at once, and the app plays no super reaction effects yet",
    ),
    (
        "AlwaysAnimate",
        "statusEmojis",
        "the app draws every custom status emoji as a still picture (the pinned client's member list plays an \
         animated one), so there is nothing playing to force",
    ),
    (
        "AlwaysAnimate",
        "serverBanners",
        "the channel list header does not draw the server's banner yet, so there is no banner to play",
    ),
    (
        "AlwaysTrust",
        "file",
        "the app does not show the pinned client's \"Potentially Dangerous Download\" dialog yet (module 432518, opened from module 889558), so there is no dialog to remove",
    ),
    (
        "GameActivityToggle",
        "location",
        "the original only reads it while EquicordToolbox is on, which is not ported; the button stays next to \
         Mute/Deafen as with the default",
    ),
    (
        "CallTimer",
        "watchLargeGuilds",
        "the original subscribes to every server's events for it (`GUILD_SUBSCRIPTIONS_FLUSH`); plugin code sends \
         nothing, so times come from the voice states the app already receives",
    ),
    (
        "ShowConnections",
        "showGithubOrgs",
        "the original asks api.github.com for the organisations of a GitHub account; plugin code sends nothing, so \
         only the accounts Discord lists show",
    ),
    (
        "ShowBadgesInChat",
        "showEquicordDonor",
        "mod donor and contributor lists from external endpoints are not bundled; only Discord profile and Nitro badges are rendered in chat",
    ),
    (
        "ShowBadgesInChat",
        "EquicordDonorPosition",
        "mod donor and contributor lists from external endpoints are not bundled; only Discord profile and Nitro badges are rendered in chat",
    ),
    (
        "ShowBadgesInChat",
        "showEquicordContributor",
        "mod donor and contributor lists from external endpoints are not bundled; only Discord profile and Nitro badges are rendered in chat",
    ),
    (
        "ShowBadgesInChat",
        "EquicordContributorPosition",
        "mod donor and contributor lists from external endpoints are not bundled; only Discord profile and Nitro badges are rendered in chat",
    ),
    (
        "ShowBadgesInChat",
        "showVencordDonor",
        "mod donor and contributor lists from external endpoints are not bundled; only Discord profile and Nitro badges are rendered in chat",
    ),
    (
        "ShowBadgesInChat",
        "VencordDonorPosition",
        "mod donor and contributor lists from external endpoints are not bundled; only Discord profile and Nitro badges are rendered in chat",
    ),
    (
        "ShowBadgesInChat",
        "showVencordContributor",
        "mod donor and contributor lists from external endpoints are not bundled; only Discord profile and Nitro badges are rendered in chat",
    ),
    (
        "ShowBadgesInChat",
        "VencordContributorPosition",
        "mod donor and contributor lists from external endpoints are not bundled; only Discord profile and Nitro badges are rendered in chat",
    ),
    (
        "ChannelTabs",
        "animationQuestsActive",
        "no animated gradient is drawn on Quests tabs in this client",
    ),
];

/// Settings shown only while a switch of the same plugin is on (`hidden` in the original); an empty switch is never
/// on, so its setting is never listed (`hidden: true`).
pub(crate) const SHOWN_WHEN: &[(&str, &str, &str)] = &[
    // `hidden: true`: the default of entries stored without their own Ignore Bots.
    ("KeywordNotify", "ignoreBots", ""),
    // COMPONENT settings that also keep a value: the card's own section shows and changes the two folders.
    ("MessageLoggerEnhanced", "imageCacheDir", ""),
    ("MessageLoggerEnhanced", "logsDir", ""),
    // CustomRPC's private settings (`withPrivateSettings`): its own form edits them.
    ("CustomRPC", "appID", ""),
    ("CustomRPC", "appName", ""),
    ("CustomRPC", "details", ""),
    ("CustomRPC", "detailsURL", ""),
    ("CustomRPC", "state", ""),
    ("CustomRPC", "stateURL", ""),
    ("CustomRPC", "type", ""),
    ("CustomRPC", "streamLink", ""),
    ("CustomRPC", "timestampMode", ""),
    ("CustomRPC", "startTime", ""),
    ("CustomRPC", "endTime", ""),
    ("CustomRPC", "imageBig", ""),
    ("CustomRPC", "imageBigURL", ""),
    ("CustomRPC", "imageBigTooltip", ""),
    ("CustomRPC", "imageSmall", ""),
    ("CustomRPC", "imageSmallURL", ""),
    ("CustomRPC", "imageSmallTooltip", ""),
    ("CustomRPC", "buttonOneText", ""),
    ("CustomRPC", "buttonOneURL", ""),
    ("CustomRPC", "buttonTwoText", ""),
    ("CustomRPC", "buttonTwoURL", ""),
    ("CustomRPC", "partySize", ""),
    ("CustomRPC", "partyMaxSize", ""),
    // `hidden: () => !settings.store.resendOnFail`.
    ("BetterForwards", "forwardPreface", "resendOnFail"),
    (
        "MessageClickActions",
        "additionalReactEmojis",
        "addAdditionalReacts",
    ),
    // Folded by a click on the "Direct Messages" title.
    ("PinDMs", "dmSectionCollapsed", ""),
    // `hidden: !IS_DEV`: a development setting.
    ("UserPFP", "databaseSource", ""),
    // `hidden: true`: the service's address, and the "Hold on" dialog's answer.
    ("Decor", "baseUrl", ""),
    ("Decor", "agreedToGuidelines", ""),
    // `hidden: true`: Quoter's dialog remembers its switches in these.
    ("Quoter", "grayscale", ""),
    ("Quoter", "showWatermark", ""),
    ("Quoter", "saveAsGif", ""),
    // `hidden: true`: FileUpload's provider settings are edited inside its custom configuration panel.
    ("FileUpload", "serviceType", ""),
    ("FileUpload", "serviceUrl", ""),
    ("FileUpload", "ziplineStripExtension", ""),
    ("FileUpload", "ziplineOriginalName", ""),
    ("FileUpload", "folderId", ""),
    ("FileUpload", "encryptingHostUrlStyle", ""),
    ("FileUpload", "encryptingHostDomains", ""),
    ("FileUpload", "encryptingHostTitle", ""),
    ("FileUpload", "encryptingHostColor", ""),
    ("FileUpload", "encryptingHostFakelink", ""),
    ("FileUpload", "s3Endpoint", ""),
    ("FileUpload", "s3Bucket", ""),
    ("FileUpload", "s3Region", ""),
    ("FileUpload", "s3PublicUrl", ""),
    ("FileUpload", "s3Prefix", ""),
    ("FileUpload", "s3ForcePathStyle", ""),
    ("FileUpload", "litterboxExpiry", ""),
    ("FileUpload", "disableFallbacks", ""),
    ("FileUpload", "autoSend", ""),
    ("FileUpload", "autoFormat", ""),
    ("FileUpload", "bypassDiscordUpload", ""),
    ("FileUpload", "bypassDiscordUploadOnlyOverLimit", ""),
    ("FileUpload", "customDiscordFileSizeLimitMB", ""),
    ("FileUpload", "fallbackOrder", ""),
    ("FileUpload", "uploadTimeoutMs", ""),
    ("FileUpload", "stripQueryParams", ""),
    ("FileUpload", "embedProxyEnabled", ""),
    ("FileUpload", "embedProxyService", ""),
    ("FileUpload", "apngToGif", ""),
    ("FileUpload", "preserveOriginalFilename", ""),
    ("FileUpload", "autoCopy", ""),
    ("FileUpload", "webdavUrl", ""),
    ("FileUpload", "webdavUsername", ""),
    ("FileUpload", "webdavDirectory", ""),
    ("FileUpload", "webdavServerType", ""),
    ("FileUpload", "webdavShareType", ""),
    ("FileUpload", "uploadAllowedFileTypes", ""),
];

/// MoreUserTags' `tagSettings` record fields and 7 default tags.
const MORE_USER_TAG_OPTIONS: &[(&str, Lit)] = &[
    ("Webhook — Messages sent by webhooks", Lit::Str("WEBHOOK")),
    ("Owner — Owns the server", Lit::Str("OWNER")),
    (
        "Admin — Has the administrator permission",
        Lit::Str("ADMINISTRATOR"),
    ),
    (
        "Staff — Can manage the server, channels or roles",
        Lit::Str("MODERATOR_STAFF"),
    ),
    (
        "Mod — Can manage messages or kick/ban people",
        Lit::Str("MODERATOR"),
    ),
    (
        "VC Mod — Can manage voice chats",
        Lit::Str("VOICE_MODERATOR"),
    ),
    ("Chat Mod — Can timeout people", Lit::Str("CHAT_MODERATOR")),
];

const MORE_USER_TAG_FIELDS: &[ListField] = &[
    ListField {
        key: "tag",
        label: "Tag",
        description: "",
        kind: ListFieldKind::Select {
            options: MORE_USER_TAG_OPTIONS,
            default: 0,
        },
    },
    ListField {
        key: "text",
        label: "Tag Text",
        description: "",
        kind: ListFieldKind::Text {
            default: "",
            max_len: 32,
            placeholder: "Text on tag",
        },
    },
    ListField {
        key: "showInChat",
        label: "Show in messages",
        description: "",
        kind: ListFieldKind::Switch { default: true },
    },
    ListField {
        key: "showInNotChat",
        label: "Show in member list and profiles",
        description: "",
        kind: ListFieldKind::Switch { default: true },
    },
];

const MORE_USER_TAG_DEFAULTS: &[&[(&str, Lit)]] = &[
    &[("tag", Lit::Str("WEBHOOK")), ("text", Lit::Str("Webhook"))],
    &[("tag", Lit::Str("OWNER")), ("text", Lit::Str("Owner"))],
    &[
        ("tag", Lit::Str("ADMINISTRATOR")),
        ("text", Lit::Str("Admin")),
    ],
    &[
        ("tag", Lit::Str("MODERATOR_STAFF")),
        ("text", Lit::Str("Staff")),
    ],
    &[("tag", Lit::Str("MODERATOR")), ("text", Lit::Str("Mod"))],
    &[
        ("tag", Lit::Str("VOICE_MODERATOR")),
        ("text", Lit::Str("VC Mod")),
    ],
    &[
        ("tag", Lit::Str("CHAT_MODERATOR")),
        ("text", Lit::Str("Chat Mod")),
    ],
];

const FRIEND_TAG_FIELDS: &[ListField] = &[
    ListField {
        key: "tagName",
        label: "Name",
        description: "Tag name used in &tag quick switcher searches.",
        kind: ListFieldKind::Text {
            default: "",
            max_len: 64,
            placeholder: "Tag name",
        },
    },
    ListField {
        key: "userIds",
        label: "Users",
        description: "Comma-separated user IDs assigned to this tag.",
        kind: ListFieldKind::Text {
            default: "",
            max_len: 2048,
            placeholder: "User IDs (comma-separated)",
        },
    },
];

const BAN_REASON_DELETE_OPTIONS: &[(&str, Lit)] = &[
    ("Discord default", Lit::Str("default")),
    ("Don't delete any", Lit::Int(0)),
    ("Previous hour", Lit::Int(3600)),
    ("Previous 6 hours", Lit::Int(21600)),
    ("Previous 12 hours", Lit::Int(43200)),
    ("Previous 24 hours", Lit::Int(86400)),
    ("Previous 3 days", Lit::Int(259200)),
    ("Previous 7 days", Lit::Int(604800)),
];

const BAN_REASON_FIELDS: &[ListField] = &[
    ListField {
        key: "text",
        label: "Reason",
        description: "Custom ban reason shown in the ban dialog.",
        kind: ListFieldKind::Text {
            default: "",
            max_len: 512,
            placeholder: "Reason",
        },
    },
    ListField {
        key: "deleteSeconds",
        label: "Auto-delete Duration",
        description: "Message history auto-delete duration when selecting this reason.",
        kind: ListFieldKind::Select {
            options: BAN_REASON_DELETE_OPTIONS,
            default: 0,
        },
    },
];

const URL_PATTERN_FIELDS: &[ListField] = &[
    ListField {
        key: "pattern",
        label: "Pattern",
        description: "Glob pattern to match URLs (* and ? wildcards).",
        kind: ListFieldKind::Text {
            default: "",
            max_len: 512,
            placeholder: "*.example.com/*",
        },
    },
    ListField {
        key: "color",
        label: "Color",
        description: "Hex highlight color (#RRGGBB).",
        kind: ListFieldKind::Text {
            default: "#eb7396",
            max_len: 16,
            placeholder: "#eb7396",
        },
    },
];

/// TextReplace's `scope` select options.
const TEXT_REPLACE_SCOPES: &[(&str, Lit)] = &[
    (
        "Apply to your messages (visible to everyone)",
        Lit::Str("myMessages"),
    ),
    (
        "Apply to others' messages (only visible to you)",
        Lit::Str("othersMessages"),
    ),
    ("Apply to all messages", Lit::Str("allMessages")),
];

const TEXT_REPLACE_STRING_FIELDS: &[ListField] = &[
    ListField {
        key: "name",
        label: "Name",
        description: "An optional name to help you identify this rule.",
        kind: ListFieldKind::Text {
            default: "",
            max_len: 200,
            placeholder: "Rule name (optional)",
        },
    },
    ListField {
        key: "find",
        label: "Find",
        description: "The text to replace",
        kind: ListFieldKind::Text {
            default: "",
            max_len: 10_000,
            placeholder: "The text to replace",
        },
    },
    ListField {
        key: "replace",
        label: "Replace",
        description: "The text to replace the found text with",
        kind: ListFieldKind::Text {
            default: "",
            max_len: 10_000,
            placeholder: "The text to replace the found text with",
        },
    },
    ListField {
        key: "onlyIfIncludes",
        label: "Only if includes",
        description: "Optionally, only apply this rule if the message includes this text.",
        kind: ListFieldKind::Text {
            default: "",
            max_len: 10_000,
            placeholder: "Only if message includes...",
        },
    },
    ListField {
        key: "scope",
        label: "Scope",
        description: "",
        kind: ListFieldKind::Select {
            options: TEXT_REPLACE_SCOPES,
            default: 0,
        },
    },
];

const TEXT_REPLACE_REGEX_FIELDS: &[ListField] = &[
    TEXT_REPLACE_STRING_FIELDS[0],
    ListField {
        key: "find",
        label: "Find",
        description: "The regex pattern",
        kind: ListFieldKind::Text {
            default: "",
            max_len: 10_000,
            placeholder: "The regex pattern (e.g. /word/gi)",
        },
    },
    TEXT_REPLACE_STRING_FIELDS[2],
    TEXT_REPLACE_STRING_FIELDS[3],
    TEXT_REPLACE_STRING_FIELDS[4],
];

const CONTENT_WARNING_FIELDS: &[ListField] = &[ListField {
    key: "word",
    label: "",
    description: "",
    kind: ListFieldKind::Text {
        default: "",
        max_len: 200,
        placeholder: "Word",
    },
}];

/// Every plugin, in the order the Plugins page lists them (by name).
const BETTER_BACKREADING_SCROLL_MODE_OPTIONS: &[(&str, Lit)] = &[
    ("Saved Position > Latest Message", Lit::Str("savedLatest")),
    (
        "Saved Position > Oldest Unread > Latest Message",
        Lit::Str("saved"),
    ),
    ("Oldest Unread > Latest Message", Lit::Str("unread")),
    ("Latest Message", Lit::Str("bottom")),
    ("Discord Default", Lit::Str("default")),
];

const QUESTIFY_BUTTON_DISPLAY_OPTIONS: &[(&str, Lit)] = &[
    ("Always", Lit::Str("always")),
    ("Unclaimed", Lit::Str("unclaimed")),
    ("Never", Lit::Str("never")),
];

const QUESTIFY_BUTTON_INDICATOR_OPTIONS: &[(&str, Lit)] = &[
    ("Pill", Lit::Str("pill")),
    ("Badge", Lit::Str("badge")),
    ("Both", Lit::Str("both")),
    ("None", Lit::Str("none")),
];

const QUESTIFY_BUTTON_ACTION_OPTIONS: &[(&str, Lit)] = &[
    ("Open Quests", Lit::Str("open-quests")),
    ("Context Menu", Lit::Str("context-menu")),
    ("Plugin Settings", Lit::Str("plugin-settings")),
    ("Nothing", Lit::Str("nothing")),
];

const QUESTIFY_FETCH_INTERVAL_OPTIONS: &[(&str, Lit)] = &[
    ("Disabled", Lit::Int(0)),
    ("30 Minutes", Lit::Int(1800)),
    ("45 Minutes", Lit::Int(2700)),
    ("1 Hour", Lit::Int(3600)),
    ("3 Hours", Lit::Int(10800)),
    ("6 Hours", Lit::Int(21600)),
    ("12 Hours", Lit::Int(43200)),
];

const QUESTIFY_GRADIENT_OPTIONS: &[(&str, Lit)] = &[
    ("Intense Restyle Gradient", Lit::Str("intense")),
    ("Default Restyle Gradient", Lit::Str("default")),
    ("Subtle Black Gradient", Lit::Str("black")),
    ("No Gradient", Lit::Str("hide")),
];

const QUESTIFY_UNCLAIMED_SUBSORT_OPTIONS: &[(&str, Lit)] = &[
    ("Added (Newest)", Lit::Str("Recent DESC")),
    ("Added (Oldest)", Lit::Str("Recent ASC")),
    ("Expiring (Soonest)", Lit::Str("Expiring ASC")),
    ("Expiring (Latest)", Lit::Str("Expiring DESC")),
];

const QUESTIFY_CLAIMED_SUBSORT_OPTIONS: &[(&str, Lit)] = &[
    ("Added (Newest)", Lit::Str("Recent DESC")),
    ("Added (Oldest)", Lit::Str("Recent ASC")),
    ("Claimed (Most Recent)", Lit::Str("Claimed DESC")),
    ("Claimed (Least Recent)", Lit::Str("Claimed ASC")),
];

const QUESTIFY_EXPIRED_SUBSORT_OPTIONS: &[(&str, Lit)] = &[
    ("Added (Newest)", Lit::Str("Recent DESC")),
    ("Added (Oldest)", Lit::Str("Recent ASC")),
    ("Expired (Most Recent)", Lit::Str("Expiring DESC")),
    ("Expired (Least Recent)", Lit::Str("Expiring ASC")),
];

const QUESTIFY_INCLUDED_TYPE_OPTIONS: &[(&str, Lit)] = &[
    ("Watch Video", Lit::Str("WATCH_VIDEO")),
    ("Watch Video on Mobile", Lit::Str("WATCH_VIDEO_ON_MOBILE")),
    ("Achievement in Activity", Lit::Str("ACHIEVEMENT_IN_ACTIVITY")),
    ("Achievement in Game", Lit::Str("ACHIEVEMENT_IN_GAME")),
    ("Play Activity", Lit::Str("PLAY_ACTIVITY")),
    ("Play on Desktop", Lit::Str("PLAY_ON_DESKTOP")),
    ("Play on Desktop V2", Lit::Str("PLAY_ON_DESKTOP_V2")),
    ("Stream on Desktop", Lit::Str("STREAM_ON_DESKTOP")),
    ("Play on PlayStation", Lit::Str("PLAY_ON_PLAYSTATION")),
    ("Play on Xbox", Lit::Str("PLAY_ON_XBOX")),
    ("Reward Codes", Lit::Str("1")),
    ("In-Game Items", Lit::Str("2")),
    ("Profile Collectibles", Lit::Str("3")),
    ("Orbs", Lit::Str("4")),
    ("Nitro Codes", Lit::Str("5")),
];

const QUESTIFY_INCLUDED_TYPE_FIELDS: &[ListField] = &[
    ListField {
        key: "type",
        label: "Quest or Reward Type",
        description: "Task or reward type included in badge counts and alerts.",
        kind: ListFieldKind::Select {
            options: QUESTIFY_INCLUDED_TYPE_OPTIONS,
            default: 0,
        },
    },
    ListField {
        key: "enabled",
        label: "Included",
        description: "Count and notify for Quests of this type.",
        kind: ListFieldKind::Switch { default: true },
    },
];

const QUESTIFY_INCLUDED_TYPE_DEFAULTS: &[&[(&str, Lit)]] = &[
    &[("type", Lit::Str("WATCH_VIDEO")), ("enabled", Lit::Bool(true))],
    &[("type", Lit::Str("WATCH_VIDEO_ON_MOBILE")), ("enabled", Lit::Bool(true))],
    &[("type", Lit::Str("ACHIEVEMENT_IN_ACTIVITY")), ("enabled", Lit::Bool(true))],
    &[("type", Lit::Str("ACHIEVEMENT_IN_GAME")), ("enabled", Lit::Bool(true))],
    &[("type", Lit::Str("PLAY_ACTIVITY")), ("enabled", Lit::Bool(true))],
    &[("type", Lit::Str("PLAY_ON_DESKTOP")), ("enabled", Lit::Bool(true))],
    &[("type", Lit::Str("PLAY_ON_DESKTOP_V2")), ("enabled", Lit::Bool(true))],
    &[("type", Lit::Str("STREAM_ON_DESKTOP")), ("enabled", Lit::Bool(true))],
    &[("type", Lit::Str("PLAY_ON_PLAYSTATION")), ("enabled", Lit::Bool(true))],
    &[("type", Lit::Str("PLAY_ON_XBOX")), ("enabled", Lit::Bool(true))],
    &[("type", Lit::Str("1")), ("enabled", Lit::Bool(true))],
    &[("type", Lit::Str("2")), ("enabled", Lit::Bool(true))],
    &[("type", Lit::Str("3")), ("enabled", Lit::Bool(true))],
    &[("type", Lit::Str("4")), ("enabled", Lit::Bool(true))],
    &[("type", Lit::Str("5")), ("enabled", Lit::Bool(true))],
];

const QUESTIFY_AUTOCOMPLETE_TYPE_OPTIONS: &[(&str, Lit)] = &[
    ("Watch Video (Desktop)", Lit::Str("WATCH_VIDEO")),
    ("Watch Video (Mobile)", Lit::Str("WATCH_VIDEO_ON_MOBILE")),
    ("Achievement in Activity", Lit::Str("ACHIEVEMENT_IN_ACTIVITY")),
    ("Play Activity", Lit::Str("PLAY_ACTIVITY")),
    ("Play on Desktop", Lit::Str("PLAY_ON_DESKTOP")),
    ("Stream on Desktop", Lit::Str("STREAM_ON_DESKTOP")),
    ("Play on PlayStation", Lit::Str("PLAY_ON_PLAYSTATION")),
    ("Play on Xbox", Lit::Str("PLAY_ON_XBOX")),
];

const QUESTIFY_AUTOCOMPLETE_TYPE_FIELDS: &[ListField] = &[
    ListField {
        key: "type",
        label: "Quest Task Type",
        description: "Task type eligible for background auto-complete.",
        kind: ListFieldKind::Select {
            options: QUESTIFY_AUTOCOMPLETE_TYPE_OPTIONS,
            default: 0,
        },
    },
    ListField {
        key: "enabled",
        label: "Auto-complete",
        description: "Allow auto-completing Quests of this task type.",
        kind: ListFieldKind::Switch { default: false },
    },
];

const QUESTIFY_AUTOCOMPLETE_TYPE_DEFAULTS: &[&[(&str, Lit)]] = &[
    &[("type", Lit::Str("WATCH_VIDEO")), ("enabled", Lit::Bool(false))],
    &[("type", Lit::Str("WATCH_VIDEO_ON_MOBILE")), ("enabled", Lit::Bool(false))],
    &[("type", Lit::Str("ACHIEVEMENT_IN_ACTIVITY")), ("enabled", Lit::Bool(false))],
    &[("type", Lit::Str("PLAY_ACTIVITY")), ("enabled", Lit::Bool(false))],
    &[("type", Lit::Str("PLAY_ON_DESKTOP")), ("enabled", Lit::Bool(false))],
    &[("type", Lit::Str("STREAM_ON_DESKTOP")), ("enabled", Lit::Bool(false))],
    &[("type", Lit::Str("PLAY_ON_PLAYSTATION")), ("enabled", Lit::Bool(false))],
    &[("type", Lit::Str("PLAY_ON_XBOX")), ("enabled", Lit::Bool(false))],
];

pub(crate) const DEFS: &[Def] = &[
    Def {
        id: "AccountPanelServerProfile",
        name: "AccountPanelServerProfile",
        description: "Right click your account panel in the bottom left to view your profile in the current server",
        origin: Origin::Vencord,
        source: "src/plugins/accountPanelServerProfile/index.tsx",
        authors: &["Nuckyz", "Relitrix"],
        default_on: false,
        settings: &[Setting {
            key: "prioritizeServerProfile",
            label: "Prioritize Server Profile",
            description: "Prioritize Server Profile when left clicking your account panel",
            kind: Kind::Switch { default: false },
        }],
    },
    Def {
        id: "AddAttachments",
        name: "AddAttachments",
        description: "Allows you to add attachments while editing a message.",
        origin: Origin::Vencord,
        source: "src/plugins/addAttachments/index.tsx",
        authors: &["Lumap"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "AltKrispSwitch",
        name: "AltKrispSwitch",
        description: "Makes the Noise Suppression Popout switch between None and Krisp instead of Krisp and Standard",
        origin: Origin::Equicord,
        source: "src/equicordplugins/altKrispSwitch/index.ts",
        authors: &["newwares"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "AlwaysAnimate",
        name: "AlwaysAnimate",
        description: "Animates anything that can be animated",
        origin: Origin::Vencord,
        source: "src/plugins/alwaysAnimate/index.ts",
        authors: &["Fiery"],
        default_on: false,
        settings: &[
            Setting {
                key: "icons",
                label: "Icons",
                description: "Always animate server icons, avatars, decor and more",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "statusEmojis",
                label: "Status emojis",
                description: "Always animate status emojis",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "serverBanners",
                label: "Server banners",
                description: "Always animate server banners",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "nameplates",
                label: "Nameplates",
                description: "Always animate nameplates",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "roleGradients",
                label: "Role gradients",
                description: "Always animate role gradients",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "AlwaysExpandProfiles",
        name: "AlwaysExpandProfiles",
        description: "Always expands profile popouts to the full modal",
        origin: Origin::Equicord,
        source: "src/equicordplugins/alwaysExpandProfiles/index.ts",
        authors: &["thororen"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "AlwaysTrust",
        name: "AlwaysTrust",
        description: "Removes the annoying untrusted domain and suspicious file popup.",
        origin: Origin::Vencord,
        source: "src/plugins/alwaysTrust/index.tsx",
        authors: &["zt", "trey"],
        default_on: false,
        settings: &[
            Setting {
                key: "domain",
                label: "Trust every link",
                description: "Remove the untrusted domain popup when opening links.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "file",
                label: "Trust every download",
                description: "Remove the \"Potentially Dangerous Download\" popup when opening links.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "noDeleteSafety",
                label: "No server name to delete",
                description: "Removes the enter server name requirement when deleting a server.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "confirmModal",
                label: "Ask before deleting",
                description: "Show an \"are you sure\" dialog before deleting a server (with the setting above).",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "Animalese",
        name: "Animalese",
        description: "Plays Animal Crossing animalese for every message sent (they yap a lot).",
        origin: Origin::Equicord,
        source: "src/equicordplugins/animalese/index.ts",
        authors: &["ryanamay", "Mocha"],
        default_on: false,
        settings: &[
            Setting {
                key: "volume",
                label: "Volume",
                description: "Volume of the animalese sound.",
                kind: Kind::Number {
                    default: 0.5,
                    min: 0.0,
                    max: 1.0,
                    step: 0.05,
                },
            },
            Setting {
                key: "speed",
                label: "Speed",
                description: "Speed of the animalese sound.",
                kind: Kind::Number {
                    default: 1.0,
                    min: 0.5,
                    max: 1.5,
                    step: 0.05,
                },
            },
            Setting {
                key: "pitch",
                label: "Pitch",
                description: "Pitch multiplier.",
                kind: Kind::Number {
                    default: 1.0,
                    min: 0.75,
                    max: 1.5,
                    step: 0.05,
                },
            },
            Setting {
                key: "messageLengthLimit",
                label: "Message Length Limit",
                description: "Maximum length of message to process.",
                kind: Kind::Number {
                    default: 50.,
                    min: 10.,
                    max: 500.,
                    step: 10.,
                },
            },
            Setting {
                key: "processOwnMessages",
                label: "Process Own Messages",
                description: "Enable to yap your own messages too.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "soundQuality",
                label: "Sound Quality",
                description: "Quality of sound clips to use.",
                kind: Kind::Select {
                    options: &[
                        ("High", Lit::Str("high")),
                        ("Medium", Lit::Str("med")),
                        ("Low", Lit::Str("low")),
                    ],
                    default: 0,
                },
            },
        ],
    },
    Def {
        id: "AnonymiseFileNames",
        name: "AnonymiseFileNames",
        description: "Anonymise uploaded file names.",
        origin: Origin::Vencord,
        source: "src/plugins/anonymiseFileNames/index.tsx",
        authors: &["fawn"],
        default_on: false,
        settings: &[
            Setting {
                key: "anonymiseByDefault",
                label: "Anonymise by default",
                description: "Whether to anonymise file names by default.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "spoilerMessages",
                label: "Spoiler files",
                description: "Mark anonymised files as spoilers.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "method",
                label: "Anonymising method",
                description: "How the new name is made.",
                kind: Kind::Select {
                    options: &[
                        ("Random Characters", Lit::Int(0)),
                        ("Consistent", Lit::Int(1)),
                        ("Timestamp", Lit::Int(2)),
                        ("Date", Lit::Int(3)),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "randomisedLength",
                label: "Random characters length",
                description: "How many random characters the name has (Random Characters).",
                kind: Kind::Number {
                    default: 7.,
                    min: 1.,
                    max: 100.,
                    step: 1.,
                },
            },
            Setting {
                key: "consistent",
                label: "Consistent filename",
                description: "The name every file gets (Consistent).",
                kind: Kind::Text {
                    default: "image",
                    max_len: 200,
                },
            },
            Setting {
                key: "dateFormat",
                label: "Date format",
                description: "YYYY, MM, DD, HH, mm, ss, SSS are supported (Date).",
                kind: Kind::Text {
                    default: "YYYY-MM-DD_HH-mm-ss-SSS",
                    max_len: 200,
                },
            },
        ],
    },
    Def {
        id: "AtSomeone",
        name: "AtSomeone",
        description: "Mention someone randomly",
        origin: Origin::Equicord,
        source: "src/equicordplugins/atSomeone/index.ts",
        authors: &["Joona"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "AutoDNDWhilePlaying",
        name: "AutoDNDWhilePlaying",
        description: "Automatically updates your online status (online, idle, dnd) when launching games",
        origin: Origin::Vencord,
        source: "src/plugins/autoDndWhilePlaying.discordDesktop/index.ts",
        authors: &["thororen"],
        default_on: false,
        settings: &[Setting {
            key: "statusToSet",
            label: "Status To Set",
            description: "Status to set while playing a game",
            kind: Kind::Select {
                options: &[
                    ("Online", Lit::Str("online")),
                    ("Idle", Lit::Str("idle")),
                    ("Do Not Disturb", Lit::Str("dnd")),
                    ("Invisible", Lit::Str("invisible")),
                ],
                default: 2,
            },
        }],
    },
    Def {
        id: "AutoJumpToMessage",
        name: "AutoJumpToMessage",
        description: "Automatically opens the channel from new messages.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/autoJumpToMessage/index.ts",
        authors: &["k304"],
        default_on: false,
        settings: &[Setting {
            key: "onlyWhenUnfocused",
            label: "Only When Unfocused",
            description: "Only automatically jump to messages when Discord's window is unfocused.",
            kind: Kind::Switch { default: true },
        }],
    },
    Def {
        id: "AutoZipper",
        name: "AutoZipper",
        description: "Automatically zips specified file types and folders before uploading to Discord",
        origin: Origin::Equicord,
        source: "src/equicordplugins/autoZipper/index.ts",
        authors: &["SSnowly"],
        default_on: false,
        settings: &[Setting {
            key: "extensions",
            label: "Extensions",
            description: "Comma-separated list of file extensions to auto-zip (e.g., .psd,.blend,.exe,.dmg)",
            kind: Kind::Text {
                default: ".psd,.blend,.exe,.dmg,.app,.apk,.iso",
                max_len: 1000,
            },
        }],
    },
    Def {
        id: "BannersEverywhere",
        name: "BannersEverywhere",
        description: "Displays banners in the member list",
        origin: Origin::Equicord,
        source: "src/equicordplugins/bannersEverywhere/index.tsx",
        authors: &["lillith <3", "AutumnVN"],
        default_on: false,
        settings: &[
            Setting {
                key: "animate",
                label: "Animate Banners",
                description: "Animate banners instead of converting to static images",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "preferNameplate",
                label: "Prefer Nameplate",
                description: "Prefer user nameplates over banners when both are set",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "BetterActivities",
        name: "BetterActivities",
        description: "Shows activity icons in the member list and allows showing all activities",
        origin: Origin::Equicord,
        source: "src/equicordplugins/betterActivities/index.tsx",
        authors: &["D3SOX", "ArjixWasTaken", "AutumnVN", "thororen"],
        default_on: false,
        settings: &[
            Setting {
                key: "memberList",
                label: "Member List",
                description: "Show activity icons in the member list",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "iconSize",
                label: "Icon Size",
                description: "Size of the activity icons",
                kind: Kind::Number {
                    default: 15.,
                    min: 10.,
                    max: 20.,
                    step: 1.,
                },
            },
            Setting {
                key: "specialFirst",
                label: "Special First",
                description: "Show special activities first (Currently Spotify and Twitch)",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "renderGifs",
                label: "Render Gifs",
                description: "Allow rendering GIFs",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "removeGameActivityStatus",
                label: "Remove Game Activity Status",
                description: "Remove game activity icon and status",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "userPopout",
                label: "User Popout",
                description: "Show all activities in the profile popout/sidebar",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "hideTooltip",
                label: "Hide Tooltip",
                description: "Hides activities in various places",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "allActivitiesStyle",
                label: "All Activities Style",
                description: "Style for showing all activities",
                kind: Kind::Select {
                    options: &[
                        ("Carousel", Lit::Str("carousel")),
                        ("List", Lit::Str("list")),
                    ],
                    default: 0,
                },
            },
        ],
    },
    Def {
        id: "BetterAudioPlayer",
        name: "BetterAudioPlayer",
        description: "Adds a spectrograph and oscilloscope visualizer to audio attachment players.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/betterAudioPlayer.desktop/index.tsx",
        authors: &["creations"],
        default_on: false,
        settings: &[
            Setting {
                key: "oscilloscope",
                label: "Oscilloscope",
                description: "Enable oscilloscope visualizer.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "spectrograph",
                label: "Spectrograph",
                description: "Enable spectrograph visualizer.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "oscilloscopeSolidColor",
                label: "Oscilloscope Solid Color",
                description: "Use a solid color for the oscilloscope.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "oscilloscopeColor",
                label: "Oscilloscope Color",
                description: "Color for the oscilloscope (R, G, B or #hex).",
                kind: Kind::Text {
                    default: "255, 255, 255",
                    max_len: 32,
                },
            },
            Setting {
                key: "spectrographSolidColor",
                label: "Spectrograph Solid Color",
                description: "Use a solid color for the spectrograph.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "spectrographColor",
                label: "Spectrograph Color",
                description: "Color for the spectrograph (R, G, B or #hex).",
                kind: Kind::Text {
                    default: "33, 150, 243",
                    max_len: 32,
                },
            },
        ],
    },
    Def {
        id: "BetterBackreading",
        name: "BetterBackreading",
        description: "Improves scrolling through older messages with larger buffers, custom fetch counts, saved channel scroll positions, and an earlier Jump To Present button.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/betterBackreading/index.tsx",
        authors: &["Etorix"],
        default_on: false,
        settings: &[
            Setting {
                key: "imageScrollMargin",
                label: "Image Preload Distance",
                description: "How far ahead to load images, in pixels (300-3000).",
                kind: Kind::Text {
                    default: "1500",
                    max_len: 4,
                },
            },
            Setting {
                key: "messageLoadBuffer",
                label: "Message Load Buffer",
                description: "How far ahead to fetch more messages, in pixels (500-3000).",
                kind: Kind::Text {
                    default: "1500",
                    max_len: 4,
                },
            },
            Setting {
                key: "useDiscordMessageCount",
                label: "Use Discord's Dynamic Message Count",
                description: "Let Discord choose how many messages to fetch based on your window and chat settings.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "messageCount",
                label: "Custom Message Count",
                description: "How many messages to fetch per history request when the dynamic count is disabled (30-100).",
                kind: Kind::Text {
                    default: "50",
                    max_len: 3,
                },
            },
            Setting {
                key: "channelOpenScrollMode",
                label: "Channel Opening Position",
                description: "Where in the chat history to open channels (Saved Position, Oldest Unread, Latest Message, or Discord Default).",
                kind: Kind::Select {
                    options: BETTER_BACKREADING_SCROLL_MODE_OPTIONS,
                    default: 1,
                },
            },
            Setting {
                key: "maximumLastReadAge",
                label: "Maximum Last-Read Age",
                description: "Maximum age of your last-read message, in minutes, to use the Oldest Unread fallback. Set to 0 for unlimited.",
                kind: Kind::Text {
                    default: "10080",
                    max_len: 7,
                },
            },
            Setting {
                key: "showJumpToPresentSooner",
                label: "Show Jump To Present Button Sooner",
                description: "Shows the Jump To Present button when scrolled 5 or more messages above the latest.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "addChatbarButton",
                label: "Add Chatbar Button",
                description: "Adds a chatbar button to quickly switch channel opening position.",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "BetterBanReasons",
        name: "BetterBanReasons",
        description: "Create custom reasons to use in the Discord ban modal, and/or show a text input by default instead of the options.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/betterBanReasons/index.tsx",
        authors: &["Inbestigator", "yonn2222"],
        default_on: false,
        settings: &[
            Setting {
                key: "reasons",
                label: "Reasons",
                description: "Your custom reasons",
                kind: Kind::List {
                    fields: BAN_REASON_FIELDS,
                    defaults: &[],
                    trailing_empty: true,
                    object_key: None,
                },
            },
            Setting {
                key: "isTextInputDefault",
                label: "Text Input Default",
                description: "Shows a text input instead of a select menu by default. (Equivalent to clicking the \"Other\" option)",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "BetterBlockedUsers",
        name: "BetterBlockedUsers",
        description: "Allows you to search in blocked users list, make names selectable in settings, skips blocked profile prompt, and groups blocked / ignored messages.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/betterBlockedUsers/index.tsx",
        authors: &["TheArmagan"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "BetterCommands",
        name: "BetterCommands",
        description: "Enhances the command system with miscellaneous improvements.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/betterCommands/index.ts",
        authors: &["thororen"],
        default_on: false,
        settings: &[Setting {
            key: "autoFillArguments",
            label: "Auto Fill Arguments",
            description: "Automatically fill command with all arguments instead of just required ones.",
            kind: Kind::Switch { default: true },
        }],
    },
    Def {
        id: "BetterFolders",
        name: "BetterFolders",
        description: "Shows server folders on dedicated sidebar and adds folder related improvements",
        origin: Origin::Vencord,
        source: "src/plugins/betterFolders/index.tsx",
        authors: &["Juby210", "AutumnVN", "Nuckyz"],
        default_on: false,
        settings: &[
            Setting {
                key: "sidebar",
                label: "Sidebar",
                description: "Display servers from folder on dedicated sidebar",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "sidebarAnim",
                label: "Sidebar Animation",
                description: "Animate opening the folder sidebar",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "closeAllFolders",
                label: "Close All Folders",
                description: "Close all folders when selecting a server not in a folder",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "closeAllHomeButton",
                label: "Close All Home Button",
                description: "Close all folders when clicking on the home button",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "closeOthers",
                label: "Close Others",
                description: "Close other folders when opening a folder",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "closeServerFolder",
                label: "Close Server Folder",
                description: "Close folder when selecting a server in that folder",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "forceOpen",
                label: "Force Open",
                description: "Force a folder to open when switching to a server of that folder",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "keepIcons",
                label: "Keep Icons",
                description: "Keep showing guild icons in the primary guild bar folder when it's open in the BetterFolders sidebar",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "showFolderIcon",
                label: "Show Folder Icon",
                description: "Show the folder icon above the folder guilds in the BetterFolders sidebar",
                kind: Kind::Select {
                    options: &[
                        ("Never", Lit::Int(0)),
                        ("Always", Lit::Int(1)),
                        ("When more than one folder is expanded", Lit::Int(2)),
                    ],
                    default: 1,
                },
            },
        ],
    },
    Def {
        id: "BetterForwards",
        name: "BetterForwards",
        description: "Message forward utilities including NSFW bypass and UI improvements.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/betterForwards/index.tsx",
        authors: &["thororen", "sadan", "nin0dev", "VillainsRule", "Davri"],
        default_on: false,
        settings: &[
            Setting {
                key: "resendOnFail",
                label: "Resend On Fail",
                description: "This will attempt to resend a forwarded message if the forward fails. Could cause unintentional pings or text spam. Bypasses NSFW restrictions.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "forwardPreface",
                label: "Forward Preface",
                description: "What should the forwarded message be prefaced with",
                kind: Kind::Select {
                    options: &[(">", Lit::Str(">")), ("-#", Lit::Str("-#"))],
                    default: 0,
                },
            },
            Setting {
                key: "dontFollowForwards",
                label: "Don't Follow Forwards",
                description: "After forwarding a single message, don't jump to it. Hold shift to ignore this behavior.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "selfForward",
                label: "Self Forward",
                description: "Show the current channel in the forward list popup.",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "BetterGifAltText",
        name: "BetterGifAltText",
        description: "Change GIF alt text from simply being 'GIF' to containing the gif tags / filename",
        origin: Origin::Vencord,
        source: "src/plugins/betterGifAltText/index.ts",
        authors: &["V"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "BetterGifPicker",
        name: "BetterGifPicker",
        description: "Makes the gif picker open the favorite category by default",
        origin: Origin::Vencord,
        source: "src/plugins/betterGifPicker/index.ts",
        authors: &["Samwich"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "BetterImageEditor",
        name: "BetterImageEditor",
        description: "Keeps a shelf of your pictures in the avatar and banner editor, and remembers how you cropped each one.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/betterImageEditor/index.tsx",
        authors: &["heart_menace"],
        default_on: false,
        settings: &[
            Setting {
                key: "librarySize",
                label: "Library Size",
                description: "How many pictures to keep on each shelf.",
                kind: Kind::Number {
                    default: 24.,
                    min: 6.,
                    max: 100.,
                    step: 1.,
                },
            },
            Setting {
                key: "rememberCrop",
                label: "Remember Crop",
                description: "Restore the zoom and position you last used for a picture.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "saveCropped",
                label: "Save Cropped Copies",
                description: "Keep a copy of each picture after you crop it.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "askBeforeSavingCropped",
                label: "Ask Before Saving Cropped",
                description: "Ask first, instead of keeping the cropped copy automatically.",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "BetterInvites",
        name: "BetterInvites",
        description: "See invites expiration date, view inviter profile and preview servers before joining by clicking the name",
        origin: Origin::Equicord,
        source: "src/equicordplugins/betterInvites/index.tsx",
        authors: &["iamme", "thororen"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "BetterMutualServers",
        name: "BetterMutualServers",
        description: "Shows roles and join dates in the Mutual Servers list.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/betterMutualServers/index.tsx",
        authors: &["Z1xus"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "BetterPlusReacts",
        name: "BetterPlusReacts",
        description: "The amount of plus before :emoji: is the message to add it to",
        origin: Origin::Equicord,
        source: "src/equicordplugins/betterPlusReacts/index.ts",
        authors: &["Joona"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "BetterPollDetails",
        name: "BetterPollDetails",
        description: "Shows poll percentages and vote counts before voting or expiration without disabling the ability to vote",
        origin: Origin::Equicord,
        source: "src/equicordplugins/betterPollDetails/index.ts",
        authors: &["lethied"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "BetterQuickReact",
        name: "MoreQuickReactions",
        description: "Improves the quick react buttons in the message context menu.",
        origin: Origin::Vencord,
        source: "src/plugins/moreQuickReactions/index.ts",
        authors: &["V", "Sqaaakoi", "i am me"],
        default_on: false,
        settings: &[
            Setting {
                key: "reactionCount",
                label: "Reaction Count",
                description: "Number of reactions (0-42)",
                kind: Kind::Number {
                    default: 5.,
                    min: 0.,
                    max: 42.,
                    step: 1.,
                },
            },
            Setting {
                key: "frequentEmojis",
                label: "Frequent Emojis",
                description: "Use frequently used emojis instead of favorite emojis",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "rows",
                label: "Rows",
                description: "Rows of quick reactions to display",
                kind: Kind::Number {
                    default: 2.,
                    min: 1.,
                    max: 16.,
                    step: 1.,
                },
            },
            Setting {
                key: "columns",
                label: "Columns",
                description: "Columns of quick reactions to display",
                kind: Kind::Number {
                    default: 4.,
                    min: 1.,
                    max: 12.,
                    step: 1.,
                },
            },
            Setting {
                key: "compactMode",
                label: "Compact Mode",
                description: "Scales the buttons to 75% of their original scale, whilst increasing the inner emoji to 125% scale. Emojis will be 93.75% of the original size. Recommended to have a minimum of 5 columns",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "scroll",
                label: "Scroll",
                description: "Enable scrolling the list of emojis",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "BetterRoleContext",
        name: "BetterRoleContext",
        description: "Adds options to copy role color / edit role / view role icon when right clicking roles in the user profile or in the member list",
        origin: Origin::Vencord,
        source: "src/plugins/betterRoleContext/index.tsx",
        authors: &["V", "goodbee", "NightmareSan"],
        default_on: false,
        settings: &[Setting {
            key: "roleIconFileFormat",
            label: "Role Icon File Format",
            description: "File format to use when viewing role icons",
            kind: Kind::Select {
                options: &[
                    ("png", Lit::Str("png")),
                    ("webp", Lit::Str("webp")),
                    ("jpg", Lit::Str("jpg")),
                ],
                default: 0,
            },
        }],
    },
    Def {
        id: "BetterRoleDot",
        name: "BetterRoleDot",
        description: "Copy role colour on RoleDot (accessibility setting) click. Also allows using both RoleDot and                       coloured names simultaneously",
        origin: Origin::Vencord,
        source: "src/plugins/betterRoleDot/index.ts",
        authors: &["V", "AutumnVN"],
        default_on: false,
        settings: &[
            Setting {
                key: "bothStyles",
                label: "Both styles",
                description: "Show both role dot and coloured names",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "copyRoleColorInProfilePopout",
                label: "Copy in profile popout",
                description: "Allow click on role dot in profile popout to copy role color",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "BetterSearch",
        name: "BetterSearch",
        description: "Allows you to use channel message search options that aren't normally available",
        origin: Origin::Vencord,
        source: "src/plugins/betterSearch/index.ts",
        authors: &["theo"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "BetterSessions",
        name: "BetterSessions",
        description: "Enhances the Logged-in Devices menu with custom session names, timestamps, and new-login alerts.",
        origin: Origin::Vencord,
        source: "src/plugins/betterSessions/index.tsx",
        authors: &["amia"],
        default_on: false,
        settings: &[
            Setting {
                key: "backgroundCheck",
                label: "Background Check",
                description: "Check for new sessions in the background and notify when detected.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "checkInterval",
                label: "Check Interval (minutes)",
                description: "How often to check for new sessions in the background.",
                kind: Kind::Number {
                    default: 20.,
                    min: 1.,
                    max: 1440.,
                    step: 1.,
                },
            },
        ],
    },
    Def {
        id: "BetterUploadButton",
        name: "BetterUploadButton",
        description: "Upload with a single click, open menu with right click.",
        origin: Origin::Vencord,
        source: "src/plugins/betterUploadButton/index.ts",
        authors: &["fawn", "V"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "BiggerStreamPreview",
        name: "BiggerStreamPreview",
        description: "This plugin allows you to enlarge stream previews",
        origin: Origin::Vencord,
        source: "src/plugins/biggerStreamPreview/index.tsx",
        authors: &["phil"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "BlockKeywords",
        name: "BlockKeywords",
        description: "Blocks messages containing specific user-defined keywords, as if the user sending them was blocked.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/blockKeywords/index.tsx",
        authors: &["catcraft", "secp192k1"],
        default_on: false,
        settings: &[
            Setting {
                key: "blockedWords",
                label: "Blocked Words",
                description: "Comma-separated list of words to block",
                kind: Kind::Text {
                    default: "",
                    max_len: 10000,
                },
            },
            Setting {
                key: "useRegex",
                label: "Use Regex",
                description: "Use each value as a regular expression when checking message content (advanced)",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "caseSensitive",
                label: "Case Sensitive",
                description: "Whether to use a case sensitive search or not",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "ignoreBlockedMessages",
                label: "Ignore Blocked Messages",
                description: "Completely ignores (recent) new messages bar",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "BlurNSFW",
        name: "BlurNSFW",
        description: "Blur attachments in NSFW channels until hovered",
        origin: Origin::Vencord,
        source: "src/plugins/blurNsfw/index.ts",
        authors: &["V"],
        default_on: false,
        settings: &[
            Setting {
                key: "blurAmount",
                label: "Blur Amount",
                description: "Blur Amount (in pixels)",
                kind: Kind::Number {
                    default: 10.,
                    min: 0.,
                    max: 100.,
                    step: 1.,
                },
            },
            Setting {
                key: "blurAllChannels",
                label: "Blur All Channels",
                description: "Blur attachments in all channels (not just NSFW)",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "ignoredChannels",
                label: "Ignored Channels",
                description: "List of channel IDs to not blur attachments in, separated by a space or comma",
                kind: Kind::Text {
                    default: "",
                    max_len: 2000,
                },
            },
        ],
    },
    Def {
        id: "BypassPinPrompt",
        name: "BypassPinPrompt",
        description: "Bypass the pin prompt when using the pin functions",
        origin: Origin::Equicord,
        source: "src/equicordplugins/bypassPinPrompt/index.ts",
        authors: &["thororen"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "BypassStatus",
        name: "BypassStatus",
        description: "Still get notifications from specific sources when in do not disturb mode. Right-click on users/channels/guilds to set them to bypass do not disturb mode.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/bypassStatus/index.tsx",
        authors: &["Inbestigator"],
        default_on: false,
        settings: &[
            Setting {
                key: "guilds",
                label: "Guilds",
                description: "Guilds to let bypass (notified when pinged anywhere in guild)",
                kind: Kind::Text {
                    default: "",
                    max_len: 4000,
                },
            },
            Setting {
                key: "channels",
                label: "Channels",
                description: "Channels to let bypass (notified when pinged in that channel)",
                kind: Kind::Text {
                    default: "",
                    max_len: 4000,
                },
            },
            Setting {
                key: "users",
                label: "Users",
                description: "Users to let bypass (notified for all messages sent in DMs)",
                kind: Kind::Text {
                    default: "",
                    max_len: 4000,
                },
            },
            Setting {
                key: "allowOutsideOfDms",
                label: "Allow Outside Of Dms",
                description: "Allow selected users to bypass status outside of DMs too (acts like a channel/guild bypass, but it's for all messages sent by the selected users)",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "notificationSound",
                label: "Notification Sound",
                description: "Whether the notification sound should be played",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "respectSilentPings",
                label: "Respect Silent Pings",
                description: "Respect silent pings (@silent / suppress notifications)",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "statusToUse",
                label: "Status To Use",
                description: "Status to use for whitelist",
                kind: Kind::Select {
                    options: &[
                        ("Online", Lit::Str("online")),
                        ("Idle", Lit::Str("idle")),
                        ("Do Not Disturb", Lit::Str("dnd")),
                        ("Invisible", Lit::Str("invisible")),
                    ],
                    default: 2,
                },
            },
        ],
    },
    Def {
        id: "CallTimer",
        name: "CallTimer",
        description: "Add call timers for all users in voice channels and in the connection status.",
        origin: Origin::Vencord,
        source: "src/plugins/callTimer/index.tsx",
        authors: &["V", "MaxHerbold", "D3SOX"],
        default_on: false,
        settings: &[
            Setting {
                key: "format",
                label: "Format",
                description: "Compact or human readable format.",
                kind: Kind::Select {
                    options: &[
                        ("30:23:00:42", Lit::Str("stopwatch")),
                        ("30d 23h 00m 42s", Lit::Str("human")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "allCallTimers",
                label: "Everyone's timer",
                description: "Add call timer to all users in a server voice channel.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "showWithoutHover",
                label: "Show without hovering",
                description: "Always show the timer without needing to hover.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "showRoleColor",
                label: "Role colour",
                description: "Show the user's role color.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "trackSelf",
                label: "Track yourself",
                description: "Also track yourself.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "showSeconds",
                label: "Show seconds",
                description: "Show seconds in the timer.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "watchLargeGuilds",
                label: "Watch large servers",
                description: "Track users in large servers.",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "CancelFriendRequest",
        name: "CancelFriendRequest",
        description: "Adds a way to cancel outgoing friend requests from profiles.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/pendingFriendRequest/index.tsx",
        authors: &["omaw"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "ChannelBadges",
        name: "ChannelBadges",
        description: "Adds badges to channels based on their type",
        origin: Origin::Equicord,
        source: "src/equicordplugins/channelBadges/index.tsx",
        authors: &["creations", "thororen"],
        default_on: false,
        settings: &[
            Setting {
                key: "oneBadgePerChannel",
                label: "One Badge Per Channel",
                description: "Show at most one badge per channel (prioritizing Locked, NSFW, and Rules over type).",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "showTextBadge",
                label: "Show Text Badge",
                description: "Show badge for text channels.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showVoiceBadge",
                label: "Show Voice Badge",
                description: "Show badge for voice channels.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showCategoryBadge",
                label: "Show Category Badge",
                description: "Show badge for category channels.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showDirectoryBadge",
                label: "Show Directory Badge",
                description: "Show badge for directory channels.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showAnnouncementThreadBadge",
                label: "Show Announcement Thread Badge",
                description: "Show badge for announcement threads.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showPublicThreadBadge",
                label: "Show Public Thread Badge",
                description: "Show badge for public threads.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showPrivateThreadBadge",
                label: "Show Private Thread Badge",
                description: "Show badge for private threads.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showStageBadge",
                label: "Show Stage Badge",
                description: "Show badge for stage channels.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showAnnouncementBadge",
                label: "Show Announcement Badge",
                description: "Show badge for announcement channels.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showForumBadge",
                label: "Show Forum Badge",
                description: "Show badge for forum channels.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showMediaBadge",
                label: "Show Media Badge",
                description: "Show badge for media channels.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showNSFWBadge",
                label: "Show NSFW Badge",
                description: "Show badge for NSFW channels.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showLockedBadge",
                label: "Show Locked Badge",
                description: "Show badge for locked channels.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showRulesBadge",
                label: "Show Rules Badge",
                description: "Show badge for the rules channel.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showUnknownBadge",
                label: "Show Unknown Badge",
                description: "Show badge for unknown channel types.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "textBadgeLabel",
                label: "Text Badge Label",
                description: "Text badge label",
                kind: Kind::Text {
                    default: "Text",
                    max_len: 64,
                },
            },
            Setting {
                key: "voiceBadgeLabel",
                label: "Voice Badge Label",
                description: "Voice badge label",
                kind: Kind::Text {
                    default: "Voice",
                    max_len: 64,
                },
            },
            Setting {
                key: "categoryBadgeLabel",
                label: "Category Badge Label",
                description: "Category badge label",
                kind: Kind::Text {
                    default: "Category",
                    max_len: 64,
                },
            },
            Setting {
                key: "announcementBadgeLabel",
                label: "Announcement Badge Label",
                description: "Announcement badge label",
                kind: Kind::Text {
                    default: "News",
                    max_len: 64,
                },
            },
            Setting {
                key: "announcementThreadBadgeLabel",
                label: "Announcement Thread Badge Label",
                description: "Announcement Thread badge label",
                kind: Kind::Text {
                    default: "News Thread",
                    max_len: 64,
                },
            },
            Setting {
                key: "publicThreadBadgeLabel",
                label: "Public Thread Badge Label",
                description: "Public Thread badge label",
                kind: Kind::Text {
                    default: "Thread",
                    max_len: 64,
                },
            },
            Setting {
                key: "privateThreadBadgeLabel",
                label: "Private Thread Badge Label",
                description: "Private Thread badge label",
                kind: Kind::Text {
                    default: "Private Thread",
                    max_len: 64,
                },
            },
            Setting {
                key: "stageBadgeLabel",
                label: "Stage Badge Label",
                description: "Stage badge label",
                kind: Kind::Text {
                    default: "Stage",
                    max_len: 64,
                },
            },
            Setting {
                key: "directoryBadgeLabel",
                label: "Directory Badge Label",
                description: "Directory badge label",
                kind: Kind::Text {
                    default: "Directory",
                    max_len: 64,
                },
            },
            Setting {
                key: "forumBadgeLabel",
                label: "Forum Badge Label",
                description: "Forum badge label",
                kind: Kind::Text {
                    default: "Forum",
                    max_len: 64,
                },
            },
            Setting {
                key: "mediaBadgeLabel",
                label: "Media Badge Label",
                description: "Media badge label",
                kind: Kind::Text {
                    default: "Media",
                    max_len: 64,
                },
            },
            Setting {
                key: "nsfwBadgeLabel",
                label: "NSFW Badge Label",
                description: "NSFW badge label",
                kind: Kind::Text {
                    default: "NSFW",
                    max_len: 64,
                },
            },
            Setting {
                key: "lockedBadgeLabel",
                label: "Locked Badge Label",
                description: "Locked badge label",
                kind: Kind::Text {
                    default: "Locked",
                    max_len: 64,
                },
            },
            Setting {
                key: "rulesBadgeLabel",
                label: "Rules Badge Label",
                description: "Rules badge label",
                kind: Kind::Text {
                    default: "Rules",
                    max_len: 64,
                },
            },
            Setting {
                key: "unknownBadgeLabel",
                label: "Unknown Badge Label",
                description: "Unknown badge label",
                kind: Kind::Text {
                    default: "Unknown",
                    max_len: 64,
                },
            },
            Setting {
                key: "textBadgeColor",
                label: "Text Badge Color",
                description: "Text badge color",
                kind: Kind::Text {
                    default: "",
                    max_len: 32,
                },
            },
            Setting {
                key: "voiceBadgeColor",
                label: "Voice Badge Color",
                description: "Voice badge color",
                kind: Kind::Text {
                    default: "",
                    max_len: 32,
                },
            },
            Setting {
                key: "categoryBadgeColor",
                label: "Category Badge Color",
                description: "Category badge color",
                kind: Kind::Text {
                    default: "",
                    max_len: 32,
                },
            },
            Setting {
                key: "announcementBadgeColor",
                label: "Announcement Badge Color",
                description: "Announcement badge color",
                kind: Kind::Text {
                    default: "",
                    max_len: 32,
                },
            },
            Setting {
                key: "announcementThreadBadgeColor",
                label: "Announcement Thread Badge Color",
                description: "Announcement Thread badge color",
                kind: Kind::Text {
                    default: "",
                    max_len: 32,
                },
            },
            Setting {
                key: "publicThreadBadgeColor",
                label: "Public Thread Badge Color",
                description: "Public Thread badge color",
                kind: Kind::Text {
                    default: "",
                    max_len: 32,
                },
            },
            Setting {
                key: "privateThreadBadgeColor",
                label: "Private Thread Badge Color",
                description: "Private Thread badge color",
                kind: Kind::Text {
                    default: "",
                    max_len: 32,
                },
            },
            Setting {
                key: "stageBadgeColor",
                label: "Stage Badge Color",
                description: "Stage badge color",
                kind: Kind::Text {
                    default: "",
                    max_len: 32,
                },
            },
            Setting {
                key: "directoryBadgeColor",
                label: "Directory Badge Color",
                description: "Directory badge color",
                kind: Kind::Text {
                    default: "",
                    max_len: 32,
                },
            },
            Setting {
                key: "forumBadgeColor",
                label: "Forum Badge Color",
                description: "Forum badge color",
                kind: Kind::Text {
                    default: "",
                    max_len: 32,
                },
            },
            Setting {
                key: "mediaBadgeColor",
                label: "Media Badge Color",
                description: "Media badge color",
                kind: Kind::Text {
                    default: "",
                    max_len: 32,
                },
            },
            Setting {
                key: "nsfwBadgeColor",
                label: "NSFW Badge Color",
                description: "NSFW badge color",
                kind: Kind::Text {
                    default: "",
                    max_len: 32,
                },
            },
            Setting {
                key: "lockedBadgeColor",
                label: "Locked Badge Color",
                description: "Locked badge color",
                kind: Kind::Text {
                    default: "",
                    max_len: 32,
                },
            },
            Setting {
                key: "rulesBadgeColor",
                label: "Rules Badge Color",
                description: "Rules badge color",
                kind: Kind::Text {
                    default: "",
                    max_len: 32,
                },
            },
            Setting {
                key: "unknownBadgeColor",
                label: "Unknown Badge Color",
                description: "Unknown badge color",
                kind: Kind::Text {
                    default: "",
                    max_len: 32,
                },
            },
        ],
    },
    Def {
        id: "ChannelTabs",
        name: "ChannelTabs",
        description: "Allows you to open channels in new tabs and bookmarks, similar to web browsers.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/channelTabs/index.tsx",
        authors: &[
            "sunnie",
            "TheKodeToad",
            "keifufu",
            "Nickyux",
            "DiabeloDEV",
            "justjxke",
            "Key",
        ],
        default_on: false,
        settings: &[
            Setting {
                key: "onStartup",
                label: "On startup",
                description: "What tabs should be opened when Discord starts.",
                kind: Kind::Select {
                    options: &[
                        ("Do nothing (open on the friends tab)", Lit::Str("nothing")),
                        ("Remember tabs from last session", Lit::Str("remember")),
                        ("Open on a specific set of tabs", Lit::Str("preset")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "showStatusIndicators",
                label: "Show Status Indicators",
                description: "Show status indicators for DMs.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showBookmarkBar",
                label: "Show Bookmark Bar",
                description: "Show the bookmark bar below or beside tabs.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "bookmarkNotificationDot",
                label: "Bookmark Notification Dot",
                description: "Show notification dot for bookmarks.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "persistUnreadCountFallback",
                label: "Persist Unread Count Fallback",
                description: "Persist unread badge fallbacks across reloads for tabs and bookmarks.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "widerTabsAndBookmarks",
                label: "Wider Tabs and Bookmarks",
                description: "Extend the length of tabs and bookmarks for larger monitors.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "tabWidthScale",
                label: "Tab Width Scale",
                description: "Tab width scale (percentage).",
                kind: Kind::Number {
                    default: 100.,
                    min: 50.,
                    max: 200.,
                    step: 5.,
                },
            },
            Setting {
                key: "tabHeightScale",
                label: "Tab Height Scale",
                description: "Tab height scale (percentage).",
                kind: Kind::Number {
                    default: 100.,
                    min: 60.,
                    max: 200.,
                    step: 5.,
                },
            },
            Setting {
                key: "renderAllTabs",
                label: "Render All Tabs",
                description: "Keep tab scroll positions and state cached for faster switching.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "switchToExistingTab",
                label: "Switch to Existing Tab",
                description: "Switch to tab if it already exists for the channel you navigate to.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "createNewTabIfNotExists",
                label: "Create New Tab If Missing",
                description: "Create a new tab if one doesn't exist for the channel you navigate to.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "enableRapidNavigation",
                label: "Enable Rapid Navigation",
                description: "Quickly navigating between channels replaces the current tab instead of creating new ones.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "rapidNavigationThreshold",
                label: "Rapid Navigation Threshold",
                description: "Time window in seconds for rapid navigation.",
                kind: Kind::Number {
                    default: 3.,
                    min: 1.,
                    max: 60.,
                    step: 1.,
                },
            },
            Setting {
                key: "tabBarPosition",
                label: "Tab Bar Position",
                description: "Where to show the tab bar.",
                kind: Kind::Select {
                    options: &[("Top", Lit::Str("top")), ("Bottom", Lit::Str("bottom"))],
                    default: 0,
                },
            },
            Setting {
                key: "enableNumberKeySwitching",
                label: "Number Key Switching",
                description: "Enable number keys (Ctrl+1..9) to switch tabs.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "numberKeySwitchCount",
                label: "Number Key Count",
                description: "Number of tabs accessible via number keys (1-9).",
                kind: Kind::Number {
                    default: 3.,
                    min: 1.,
                    max: 9.,
                    step: 1.,
                },
            },
            Setting {
                key: "enableCloseTabShortcut",
                label: "Close Tab Shortcut",
                description: "Enable close tab keyboard shortcut.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "enableNewTabShortcut",
                label: "New Tab Shortcut",
                description: "Enable new tab keyboard shortcut.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "enableTabCycleShortcut",
                label: "Cycle Tab Shortcut",
                description: "Enable tab cycling keyboard shortcut.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "closeTabKeybind",
                label: "Close Tab Keybind",
                description: "Keyboard shortcut to close the current tab.",
                kind: Kind::Text {
                    default: "CTRL+W",
                    max_len: 32,
                },
            },
            Setting {
                key: "newTabKeybind",
                label: "New Tab Keybind",
                description: "Keyboard shortcut to open a new tab.",
                kind: Kind::Text {
                    default: "CTRL+T",
                    max_len: 32,
                },
            },
            Setting {
                key: "cycleTabForwardKeybind",
                label: "Next Tab Keybind",
                description: "Keyboard shortcut to cycle to the next tab.",
                kind: Kind::Text {
                    default: "CTRL+TAB",
                    max_len: 32,
                },
            },
            Setting {
                key: "cycleTabBackwardKeybind",
                label: "Previous Tab Keybind",
                description: "Keyboard shortcut to cycle to the previous tab.",
                kind: Kind::Text {
                    default: "CTRL+SHIFT+TAB",
                    max_len: 32,
                },
            },
            Setting {
                key: "showTabNumbers",
                label: "Show Tab Numbers",
                description: "Show numbered badges on tabs.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "tabNumberPosition",
                label: "Tab Number Position",
                description: "Where to display the numbered badge on tabs.",
                kind: Kind::Select {
                    options: &[
                        ("Left side (before icon)", Lit::Str("left")),
                        ("Right side (after content)", Lit::Str("right")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "animationHover",
                label: "Animation: Hover",
                description: "Enable hover effects on tabs.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "animationSelection",
                label: "Animation: Selection",
                description: "Enable selection highlight effects on tabs.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "animationDragDrop",
                label: "Animation: Drag & Drop",
                description: "Enable drag and drop reorder styling on tabs.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "animationEnterExit",
                label: "Animation: Enter/Exit",
                description: "Enable tab creation/closing transition styling.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "animationIconPop",
                label: "Animation: Icon Pop",
                description: "Enable icon emphasis on selected tabs.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "animationCloseRotation",
                label: "Animation: Close Button",
                description: "Enable hover transition on tab close buttons.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "animationPlusPulse",
                label: "Animation: Plus Button",
                description: "Enable transition highlight for the new tab button.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "animationMentionGlow",
                label: "Animation: Mention Glow",
                description: "Enable mention highlight border/glow on tabs.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "animationCompactExpand",
                label: "Animation: Compact Expand",
                description: "Enable smooth expansion styling for compact tabs.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "animationSelectedBorder",
                label: "Animation: Selected Border",
                description: "Enable accent border styling for selected tabs.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "animationSelectedBackground",
                label: "Animation: Selected Background",
                description: "Enable selected tab background fill styling.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "animationTabShadows",
                label: "Animation: Tab Shadows",
                description: "Enable shadow styling on tabs.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "animationTabPositioning",
                label: "Animation: Tab Positioning",
                description: "Enable smooth tab repositioning transitions.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "animationResizeHandle",
                label: "Animation: Resize Handle",
                description: "Enable transition styling for tab sizing controls.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "animationQuestsActive",
                label: "Animation: Quests Active",
                description: "Enable gradient animations on Quests tab.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "compactAutoExpandSelected",
                label: "Expand Selected Compact Tabs",
                description: "Automatically expand compact tabs when selected to show the full channel name.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "compactAutoExpandOnHover",
                label: "Expand Compact Tabs on Hover",
                description: "Automatically expand compact tabs on hover to show the full channel name.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "openInNewTabAutoSwitch",
                label: "Switch on Open in New Tab",
                description: "Automatically switch to new tabs opened from 'Open in New Tab'.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "bookmarksIndependentFromTabs",
                label: "Independent Bookmarks",
                description: "Bookmarks navigate independently without altering open tabs.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showResizeHandle",
                label: "Show Tab Resize Controls",
                description: "Show resize controls to adjust tab width.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "openNewTabsInCompactMode",
                label: "Open New Tabs in Compact Mode",
                description: "Open all newly created tabs in compact mode by default.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "newTabButtonBehavior",
                label: "Inline New Tab Button",
                description: "New tab (+) button follows tabs instead of staying pinned to the right.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "oneTabPerServer",
                label: "One Tab Per Server",
                description: "Limit to one tab per server by reusing that server's existing tab.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "maxOpenTabs",
                label: "Max Open Tabs",
                description: "Maximum number of open tabs (0 = unlimited).",
                kind: Kind::Number {
                    default: 0.,
                    min: 0.,
                    max: 20.,
                    step: 1.,
                },
            },
        ],
    },
    Def {
        id: "CharacterCounter",
        name: "CharacterCounter",
        description: "Adds a character counter to the chat input",
        origin: Origin::Vencord,
        source: "src/plugins/characterCounter/index.tsx",
        authors: &["thororen", "creations"],
        default_on: false,
        settings: &[Setting {
            key: "colorEffects",
            label: "Color Effects",
            description: "Enable yellow/red colouring as you get closer to the character limit",
            kind: Kind::Switch { default: true },
        }],
    },
    Def {
        id: "CleanChannelName",
        name: "CleanChannelName",
        description: "Remove emoji and decoration from channel names. Reverts to the original while you're editing the channel.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/cleanChannelName/index.tsx",
        authors: &["AutumnVN"],
        default_on: false,
        settings: &[Setting {
            key: "ignoredChannels",
            label: "Ignored Channels",
            description: "Comma separated list of channel IDs to leave untouched.",
            kind: Kind::Text {
                default: "",
                max_len: 4000,
            },
        }],
    },
    Def {
        id: "CleanerChannelGroups",
        name: "CleanerChannelGroups",
        description: "Hides all channels in collapsed categories, even if they have unread messages.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/cleanerChannelGroups/index.ts",
        authors: &["justjxke"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "ClearURLs",
        name: "ClearURLs",
        description: "Removes tracking parameters from links in the messages you send and edit.",
        origin: Origin::Vencord,
        source: "src/plugins/clearURLs/index.ts",
        authors: &["adryd", "thororen"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "ClickableRoles",
        name: "ClickableRoles",
        description: "Click on roles in user profiles and the member list to see which members have them.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/clickableRoles/index.tsx",
        authors: &["prism"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "ClientSideBlock",
        name: "ClientSideBlock",
        description: "Allows you to locally hide almost all content from any user",
        origin: Origin::Equicord,
        source: "src/equicordplugins/clientSideBlock/index.tsx",
        authors: &["Samwich", "KamiRu"],
        default_on: false,
        settings: &[
            Setting {
                key: "hideVc",
                label: "Hide VC",
                description: "Hide voice channels containing blocked users.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "usersToBlock",
                label: "Users To Block",
                description: "User IDs seperated by a comma and a space",
                kind: Kind::Text {
                    default: "",
                    max_len: 4000,
                },
            },
            Setting {
                key: "hideBlockedUsers",
                label: "Hide Blocked Users",
                description: "Should blocked users should also be hidden everywhere",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "hideBlockedMessages",
                label: "Hide Blocked Messages",
                description: "Should messages from blocked users should be hidden fully (same as the old noblockedmessages plugin)",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "hideEmptyRoles",
                label: "Hide Empty Roles",
                description: "Should role headers be hidden if all of their members are blocked",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "blockedReplyDisplay",
                label: "Blocked Reply Display",
                description: "What should display instead of the message when someone replies to someone you have hidden",
                kind: Kind::Select {
                    options: &[
                        (
                            "Display text saying a hidden message was replied to",
                            Lit::Str("displayText"),
                        ),
                        ("Literally nothing", Lit::Str("hideReply")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "guildBlackList",
                label: "Guild Black List",
                description: "Guild ids to disable functionality in",
                kind: Kind::Text {
                    default: "",
                    max_len: 4000,
                },
            },
            Setting {
                key: "guildWhiteList",
                label: "Guild White List",
                description: "Guild ids to enable functionality in",
                kind: Kind::Text {
                    default: "",
                    max_len: 4000,
                },
            },
        ],
    },
    Def {
        id: "ClientTheme",
        name: "ClientTheme",
        description: "Recreation of the old client theme experiment. Add a color to your Discord client theme",
        origin: Origin::Vencord,
        source: "src/plugins/clientTheme/index.tsx",
        authors: &["Nuckyz"],
        default_on: false,
        settings: &[Setting {
            key: "color",
            label: "Theme Color",
            description: "Hex color used to tint interface surfaces",
            kind: Kind::Text {
                default: "313338",
                max_len: 16,
            },
        }],
    },
    Def {
        id: "ClipsEnhancements",
        name: "ClipsEnhancements",
        description: "Add more Clip FPS and duration options, custom clip length, RPC tagging and more",
        origin: Origin::Equicord,
        source: "src/equicordplugins/clipsEnhancements.discordDesktop/index.tsx",
        authors: &["niko", "Joona", "Key"],
        default_on: false,
        settings: &[Setting {
            key: "richPresenceTagging",
            label: "Rich Presence Tagging",
            description: "When should clips be tagged with the current Rich Presence?",
            kind: Kind::Select {
                options: &[
                    ("Always", Lit::Str("always")),
                    (
                        "Only when beginning or end of activity name matches",
                        Lit::Str("whenMatched"),
                    ),
                    ("Never", Lit::Str("never")),
                ],
                default: 1,
            },
        }],
    },
    Def {
        id: "ClipUpload",
        name: "ClipUpload",
        description: "Adds a button to upload a local video file as a Discord clip.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/clipUpload.desktop/index.tsx",
        authors: &["qdnx", "BachLe2000", "pandaptable", "zeyno36", "jahsohsani"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "CollapsibleUI",
        name: "CollapsibleUI",
        description: "A simple plugin to collapse UI elements at will, with an optional detached floating user area.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/collapsibleUi/index.tsx",
        authors: &["Benjii"],
        default_on: false,
        settings: &[
            Setting {
                key: "detachUserArea",
                label: "Detach User Area",
                description: "Makes the user panel a free-floating draggable card.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "detachedUserAreaX",
                label: "Detached User Area X",
                description: "Saved X position of the detached user panel.",
                kind: Kind::Number {
                    default: -1.,
                    min: -1.,
                    max: 10000.,
                    step: 1.,
                },
            },
            Setting {
                key: "detachedUserAreaY",
                label: "Detached User Area Y",
                description: "Saved Y position of the detached user panel.",
                kind: Kind::Number {
                    default: -1.,
                    min: -1.,
                    max: 10000.,
                    step: 1.,
                },
            },
            Setting {
                key: "guildBarCollapsed",
                label: "Collapse Server Rail",
                description: "Collapse the server icon rail.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "channelListCollapsed",
                label: "Collapse Channel List",
                description: "Collapse the channel and DM sidebar.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "membersListCollapsed",
                label: "Collapse Members List",
                description: "Collapse the member list and profile sidebar.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "chatButtonsCollapsed",
                label: "Collapse Chat Buttons",
                description: "Collapse the action buttons in the message composer.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "titleBarCollapsed",
                label: "Collapse Title Bar",
                description: "Collapse the top window title bar.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "headerBarCollapsed",
                label: "Collapse Header Bar",
                description: "Collapse the channel header toolbar.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "userAreaCollapsed",
                label: "Collapse User Area",
                description: "Collapse the bottom-left user status panel.",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "ColorSighted",
        name: "ColorSighted",
        description: "Removes the colorblind-friendly icons from statuses, just like 2015-2017 Discord.",
        origin: Origin::Vencord,
        source: "src/plugins/colorSighted/index.ts",
        authors: &["lewisakura"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "CommandPalette",
        name: "CommandPalette",
        description: "Raycast style command palette for running actions anywhere in Discord",
        origin: Origin::Equicord,
        source: "src/equicordplugins/commandPalette/index.tsx",
        authors: &["justjxke"],
        default_on: false,
        settings: &[Setting {
            key: "closeAfterExecute",
            label: "Close After Execute",
            description: "Close the palette after running a command.",
            kind: Kind::Switch { default: true },
        }],
    },
    Def {
        id: "ContentWarning",
        name: "ContentWarning",
        description: "Allows you to specify certain trigger words that will be blurred by default. Hovering/Clicking on the blurred content will reveal it.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/contentWarning/index.tsx",
        authors: &["camila314"],
        default_on: false,
        settings: &[
            Setting {
                key: "flagged",
                label: "Flagged Words",
                description: "Trigger words whose matching messages are blurred until hovered or clicked.",
                kind: Kind::List {
                    fields: CONTENT_WARNING_FIELDS,
                    defaults: &[],
                    trailing_empty: true,
                    object_key: None,
                },
            },
            Setting {
                key: "onClick",
                label: "Reveal On Click",
                description: "Only show trigger content on click instead of hover",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "CopyEmojiMarkdown",
        name: "CopyEmojiMarkdown",
        description: "Allows you to copy emojis as formatted string (<:blobcatcozy:1026533070955872337>)",
        origin: Origin::Vencord,
        source: "src/plugins/copyEmojiMarkdown/index.tsx",
        authors: &["Happy enderman", "Vishnya"],
        default_on: false,
        settings: &[Setting {
            key: "copyUnicode",
            label: "Copy Unicode",
            description: "Copy the raw unicode character instead of :name: for default emojis (👽)",
            kind: Kind::Switch { default: true },
        }],
    },
    Def {
        id: "CopyFileContents",
        name: "CopyFileContents",
        description: "Adds a button to text file attachments to copy their contents",
        origin: Origin::Vencord,
        source: "src/plugins/copyFileContents/index.tsx",
        authors: &["Obsidian", "Nuckyz"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "CopyProfileColors",
        name: "CopyProfileColors",
        description: "A plugin to copy people's profile gradient colors to clipboard.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/copyProfileColors/index.tsx",
        authors: &["Crxa", "Cortex", "Gir0fa"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "CopyStatusUrls",
        name: "CopyStatusUrls",
        description: "Copy the users status url when you right-click it",
        origin: Origin::Equicord,
        source: "src/equicordplugins/copyStatusUrls/index.ts",
        authors: &["sadan"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "CopyUserMention",
        name: "CopyUserMention",
        description: "Adds a button to copy user's mention on the user context menu, works best with ValidUser.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/copyUserMention/index.tsx",
        authors: &["Cortex", "castdrian"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "CopyUserURLs",
        name: "CopyUserURLs",
        description: "Adds a 'Copy User URL' option to the user context menu.",
        origin: Origin::Vencord,
        source: "src/plugins/copyUserURLs/index.tsx",
        authors: &["castdrian"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "CursorBuddy",
        name: "CursorBuddy",
        description: "Adds a sprite that follows your cursor.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/cursorBuddy/index.tsx",
        authors: &["Ven", "adryd", "nexpid", "ZcraftElite"],
        default_on: false,
        settings: &[
            Setting {
                key: "buddy",
                label: "Buddy",
                description: "Pick a cursor buddy",
                kind: Kind::Select {
                    options: &[
                        ("Oneko", Lit::Str("oneko")),
                        ("Fatass Horse", Lit::Str("fathorse")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "speed",
                label: "Speed",
                description: "Speed of your buddy",
                kind: Kind::Number {
                    default: 10.,
                    min: 1.,
                    max: 60.,
                    step: 1.,
                },
            },
            Setting {
                key: "fps",
                label: "Framerate",
                description: "Framerate of your buddy",
                kind: Kind::Number {
                    default: 24.,
                    min: 5.,
                    max: 60.,
                    step: 1.,
                },
            },
            Setting {
                key: "furColor",
                label: "Oneko Fur Color",
                description: "Fur hex color for Oneko",
                kind: Kind::Text {
                    default: "#FFFFFF",
                    max_len: 16,
                },
            },
            Setting {
                key: "outlineColor",
                label: "Oneko Outline Color",
                description: "Outline hex color for Oneko",
                kind: Kind::Text {
                    default: "#000000",
                    max_len: 16,
                },
            },
            Setting {
                key: "size",
                label: "Horse Size",
                description: "Size of the horse sprite",
                kind: Kind::Number {
                    default: 120.,
                    min: 32.,
                    max: 240.,
                    step: 8.,
                },
            },
            Setting {
                key: "fade",
                label: "Fade Near Cursor",
                description: "Fade the horse when the cursor is near",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "freeroam",
                label: "Free Roam",
                description: "Allow the horse to roam freely when idle",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "shake",
                label: "Window Shake",
                description: "Slightly shake the horse offset while walking",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "CustomFolderIcons",
        name: "CustomFolderIcons",
        description: "Customize server folder icons in the rail with any PNG or image.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/customFolderIcons/index.tsx",
        authors: &["sadan"],
        default_on: false,
        settings: &[Setting {
            key: "solidIcon",
            label: "Solid Background",
            description: "Use a solid color backdrop behind custom folder icons.",
            kind: Kind::Switch { default: false },
        }],
    },
    Def {
        id: "CustomIdle",
        name: "CustomIdle",
        description: "Allows you to set the time before Discord goes idle (or disable auto-idle)",
        origin: Origin::Vencord,
        source: "src/plugins/customIdle/index.ts",
        authors: &["newwares"],
        default_on: false,
        settings: &[
            Setting {
                key: "idleTimeout",
                label: "Idle Timeout",
                description: "Minutes before Discord goes idle (0 to disable auto-idle)",
                kind: Kind::Number {
                    default: 10.,
                    min: 0.,
                    max: 60.,
                    step: 1.,
                },
            },
            Setting {
                key: "remainInIdle",
                label: "Remain In Idle",
                description: "When you come back to Discord, remain idle until you confirm you want to go online",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "CustomRPC",
        name: "CustomRPC",
        description: "Add a fully customisable Rich Presence (Game status) to your Discord profile",
        origin: Origin::Vencord,
        source: "src/plugins/customRPC/index.tsx",
        authors: &["Captain", "AutumnVN", "nin0dev", "c0nnorgg"],
        default_on: false,
        settings: &[
            Setting {
                key: "enablePresence",
                label: "Enable Presence",
                description: "Whether to show the presence",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "appID",
                label: "Application ID",
                description: "",
                kind: Kind::Text {
                    default: "",
                    max_len: 600,
                },
            },
            Setting {
                key: "appName",
                label: "Application Name",
                description: "",
                kind: Kind::Text {
                    default: "",
                    max_len: 600,
                },
            },
            Setting {
                key: "details",
                label: "Detail",
                description: "",
                kind: Kind::Text {
                    default: "",
                    max_len: 600,
                },
            },
            Setting {
                key: "detailsURL",
                label: "Detail URL",
                description: "",
                kind: Kind::Text {
                    default: "",
                    max_len: 600,
                },
            },
            Setting {
                key: "state",
                label: "State",
                description: "",
                kind: Kind::Text {
                    default: "",
                    max_len: 600,
                },
            },
            Setting {
                key: "stateURL",
                label: "State URL",
                description: "",
                kind: Kind::Text {
                    default: "",
                    max_len: 600,
                },
            },
            Setting {
                key: "type",
                label: "Activity Type",
                description: "",
                kind: Kind::Number {
                    default: 0.,
                    min: 0.,
                    max: 9_007_199_254_740_991.,
                    step: 1.,
                },
            },
            Setting {
                key: "streamLink",
                label: "Stream Link",
                description: "",
                kind: Kind::Text {
                    default: "",
                    max_len: 600,
                },
            },
            Setting {
                key: "timestampMode",
                label: "Timestamp Mode",
                description: "",
                kind: Kind::Number {
                    default: 0.,
                    min: 0.,
                    max: 9_007_199_254_740_991.,
                    step: 1.,
                },
            },
            Setting {
                key: "startTime",
                label: "Start Timestamp",
                description: "",
                kind: Kind::Number {
                    default: 0.,
                    min: 0.,
                    max: 9_007_199_254_740_991.,
                    step: 1.,
                },
            },
            Setting {
                key: "endTime",
                label: "End Timestamp",
                description: "",
                kind: Kind::Number {
                    default: 0.,
                    min: 0.,
                    max: 9_007_199_254_740_991.,
                    step: 1.,
                },
            },
            Setting {
                key: "imageBig",
                label: "Large Image",
                description: "",
                kind: Kind::Text {
                    default: "",
                    max_len: 600,
                },
            },
            Setting {
                key: "imageBigURL",
                label: "Large Image URL",
                description: "",
                kind: Kind::Text {
                    default: "",
                    max_len: 600,
                },
            },
            Setting {
                key: "imageBigTooltip",
                label: "Large Image Text",
                description: "",
                kind: Kind::Text {
                    default: "",
                    max_len: 600,
                },
            },
            Setting {
                key: "imageSmall",
                label: "Small Image",
                description: "",
                kind: Kind::Text {
                    default: "",
                    max_len: 600,
                },
            },
            Setting {
                key: "imageSmallURL",
                label: "Small Image URL",
                description: "",
                kind: Kind::Text {
                    default: "",
                    max_len: 600,
                },
            },
            Setting {
                key: "imageSmallTooltip",
                label: "Small Image Text",
                description: "",
                kind: Kind::Text {
                    default: "",
                    max_len: 600,
                },
            },
            Setting {
                key: "buttonOneText",
                label: "Button1 Text",
                description: "",
                kind: Kind::Text {
                    default: "",
                    max_len: 600,
                },
            },
            Setting {
                key: "buttonOneURL",
                label: "Button1 URL",
                description: "",
                kind: Kind::Text {
                    default: "",
                    max_len: 600,
                },
            },
            Setting {
                key: "buttonTwoText",
                label: "Button2 Text",
                description: "",
                kind: Kind::Text {
                    default: "",
                    max_len: 600,
                },
            },
            Setting {
                key: "buttonTwoURL",
                label: "Button2 URL",
                description: "",
                kind: Kind::Text {
                    default: "",
                    max_len: 600,
                },
            },
            Setting {
                key: "partySize",
                label: "Party Size",
                description: "",
                kind: Kind::Number {
                    default: 0.,
                    min: 0.,
                    max: 9_007_199_254_740_991.,
                    step: 1.,
                },
            },
            Setting {
                key: "partyMaxSize",
                label: "Maximum Party Size",
                description: "",
                kind: Kind::Number {
                    default: 0.,
                    min: 0.,
                    max: 9_007_199_254_740_991.,
                    step: 1.,
                },
            },
        ],
    },
    Def {
        id: "CustomSounds",
        name: "CustomSounds",
        description: "Customize Discord's UI soundpack and override individual sounds with custom audio files.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/customSounds/index.tsx",
        authors: &["ScattrdBlade", "TheKodeToad"],
        default_on: false,
        settings: &[Setting {
            key: "soundpack",
            label: "Soundpack",
            description: "Soundpack to use instead of the Discord default.",
            kind: Kind::Select {
                options: CUSTOM_SOUNDPACKS,
                default: 0,
            },
        }],
    },
    Def {
        id: "CustomStatusTimeouts",
        name: "CustomStatusTimeouts",
        description: "Adds configurable timeout presets to the status menu.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/customStatusTimeouts/index.tsx",
        authors: &["Kiri", "thororen"],
        default_on: false,
        settings: &[
            Setting {
                key: "showForeverOnTop",
                label: "Show Forever On Top",
                description: "Places the Forever option at the top of the status timeout list.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "extraSeconds",
                label: "Extra Seconds",
                description: "Comma-separated list of seconds to add.",
                kind: Kind::Text {
                    default: "15, 30, 45",
                    max_len: 120,
                },
            },
            Setting {
                key: "extraMinutes",
                label: "Extra Minutes",
                description: "Comma-separated list of minutes to add.",
                kind: Kind::Text {
                    default: "5, 10, 30",
                    max_len: 120,
                },
            },
            Setting {
                key: "extraHours",
                label: "Extra Hours",
                description: "Comma-separated list of hours to add.",
                kind: Kind::Text {
                    default: "2, 4, 6, 12",
                    max_len: 120,
                },
            },
            Setting {
                key: "extraDays",
                label: "Extra Days",
                description: "Comma-separated list of days to add.",
                kind: Kind::Text {
                    default: "1, 2",
                    max_len: 120,
                },
            },
        ],
    },
    Def {
        id: "CustomTimestamps",
        name: "CustomTimestamps",
        description: "Custom timestamps on messages and tooltips",
        origin: Origin::Equicord,
        source: "src/equicordplugins/customTimestamps/index.tsx",
        authors: &["Rini", "nvhhr", "Suffocate", "Obsidian"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "CustomUserColors",
        name: "CustomUserColors",
        description: "Lets you add a custom color to any user, anywhere.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/customUserColors/index.tsx",
        authors: &["mochienya"],
        default_on: false,
        settings: &[
            Setting {
                key: "dmList",
                label: "DM List",
                description: "Users with custom colors defined will have their name in the DM list colored.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "colorInServers",
                label: "Color in Servers",
                description: "If name colors should be changed within servers.",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "Dearrow",
        name: "Dearrow",
        description: "Makes YouTube embed titles and thumbnails less sensationalist, powered by Dearrow",
        origin: Origin::Vencord,
        source: "src/plugins/dearrow/index.tsx",
        authors: &["Ven"],
        default_on: false,
        settings: &[
            Setting {
                key: "hideButton",
                label: "Hide Dearrow Button",
                description: "Hides the Dearrow toggle button from YouTube embeds",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "replaceElements",
                label: "Replace Elements",
                description: "Choose which elements of the embed will be replaced",
                kind: Kind::Select {
                    options: &[
                        ("Everything (Titles & Thumbnails)", Lit::Int(0)),
                        ("Titles", Lit::Int(1)),
                        ("Thumbnails", Lit::Int(2)),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "dearrowByDefault",
                label: "Dearrow by Default",
                description: "Dearrow videos automatically",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "Declutter",
        name: "Declutter",
        description: "Cleans up Discord by removing non-essential UI elements like profile effects, shop tabs, boosts, and more.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/declutter/index.tsx",
        authors: &["Leon135", "prism", "Kyuuhachi", "SomeAspy"],
        default_on: false,
        settings: &[
            Setting {
                key: "removeAvatarDecoration",
                label: "Remove Avatar Decorations",
                description: "Remove avatar decorations.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "removeNameplate",
                label: "Remove Nameplates",
                description: "Remove nameplates.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "removeProfileEffect",
                label: "Remove Profile Effects",
                description: "Remove profile animation effects on open.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "removeProfileFrame",
                label: "Remove Profile Frames",
                description: "Remove profile frames.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "removeClanTag",
                label: "Remove Clan Tags",
                description: "Remove clan tags.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "removeDisplayNameStyles",
                label: "Remove Display Name Styles",
                description: "Remove animated/styled display names in the member list.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "alwaysShowUsername",
                label: "Always Show Username",
                description: "Always show username instead of status.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "removeShopAboveDms",
                label: "Remove Shop Above DMs",
                description: "Remove shops above DMs list.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "removeQuestsAboveDms",
                label: "Remove Quests Above DMs",
                description: "Remove quests above DMs list.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "removeLibraryAboveDms",
                label: "Remove Library Above DMs",
                description: "Remove library above DMs list.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "removeFamilyCenterAboveDms",
                label: "Remove Family Center Above DMs",
                description: "Remove family center above DMs list.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "removeServerBoostInfo",
                label: "Remove Server Boost Info",
                description: "Remove server boost info above channel list.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "removeBillingSettings",
                label: "Remove Billing Settings",
                description: "Remove billing settings.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "removeGiftButton",
                label: "Remove Gift Button",
                description: "Remove gift button.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "removeUnavailableEmojiPicker",
                label: "Remove Unavailable Emojis",
                description: "Remove unavailable categories from the emoji picker.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "removeAudioMenus",
                label: "Remove Audio Menus",
                description: "Remove menus next to mute and deafen buttons.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "removeButtonTooltips",
                label: "Remove Button Tooltips",
                description: "Remove button tooltips.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "removeAccountPopoutBadges",
                label: "Remove Account Popout Badges",
                description: "Remove badges from the account popout.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "removeAccountPopoutOrbs",
                label: "Remove Account Popout Orbs",
                description: "Remove orbs from the account popout.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "removeInvisibleWarning",
                label: "Remove Invisible Warning",
                description: "Remove the invisible status warning from the account popout.",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "DecodeBase64",
        name: "DecodeBase64",
        description: "Decode Base64 content of any message and copy the decoded text.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/baseDecoder/index.tsx",
        authors: &["ThePirateStoner"],
        default_on: false,
        settings: &[Setting {
            key: "clickMethod",
            label: "Click Method",
            description: "Change the mouse click that opens Decode Base64 vs copying decoded text.",
            kind: Kind::Select {
                options: &[
                    ("Left Click to decode the base64 content.", Lit::Str("Left")),
                    (
                        "Right click to decode the base64 content.",
                        Lit::Str("Right"),
                    ),
                ],
                default: 0,
            },
        }],
    },
    Def {
        id: "Decor",
        name: "Decor",
        description: "Create and use your own custom avatar decorations, or pick your favorite from the presets.",
        origin: Origin::Vencord,
        source: "src/plugins/decor/index.tsx",
        authors: &["Fiery"],
        default_on: false,
        settings: &[
            Setting {
                key: "baseUrl",
                label: "Base URL",
                description: "Decor api url",
                kind: Kind::Text {
                    default: "https://decor.fieryflames.dev",
                    max_len: 2000,
                },
            },
            Setting {
                key: "agreedToGuidelines",
                label: "Agreed to Guidelines",
                description: "Agreed to guidelines",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "DisableCallIdle",
        name: "DisableCallIdle",
        description: "Stays in a DM call when you are alone in it, instead of leaving after three minutes.",
        origin: Origin::Vencord,
        source: "src/plugins/disableCallIdle/index.ts",
        authors: &["Nuckyz"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "DisableCameras",
        name: "DisableCameras",
        description: "Disables cameras in a call by default",
        origin: Origin::Equicord,
        source: "src/equicordplugins/disableCameras/index.tsx",
        authors: &["Joona"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "DiscordDevBanner",
        name: "DiscordDevBanner",
        description: "Enables the Discord developer banner, in which displays the build-ID",
        origin: Origin::Equicord,
        source: "src/equicordplugins/discordDevBanner/index.tsx",
        authors: &["krystalskullofficial", "thororen"],
        default_on: false,
        settings: &[Setting {
            key: "format",
            label: "Banner Format",
            description: "Format string supporting {buildChannel}, {buildNumber}, {buildHash}, {equicordVersion}, {equicordHash}, {equicordPlatform}, {clientName}, {clientVersion}, {newline}.",
            kind: Kind::Text {
                default: "{equicordIcon} Equicord {equicordVersion} ({equicordHash})",
                max_len: 512,
            },
        }],
    },
    Def {
        id: "DontRoundMyTimestamps",
        name: "DontRoundMyTimestamps",
        description: "Always rounds relative timestamps down, so 7.6y becomes 7y instead of 8y",
        origin: Origin::Vencord,
        source: "src/plugins/dontRoundMyTimestamps/index.ts",
        authors: &["Lexi"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "DownloadAllAttachments",
        name: "DownloadAllAttachments",
        description: "Adds a popover button to download all attachments in a message at once.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/downloadAllAttachments/index.tsx",
        authors: &["dhopcs", "sprxsheep"],
        default_on: false,
        settings: &[Setting {
            key: "downloadAllFileTypes",
            label: "All file types",
            description: "Also download non-media attachments. Only enable this if you trust what people send you.",
            kind: Kind::Switch { default: false },
        }],
    },
    Def {
        id: "DraftNavigator",
        name: "DraftNavigator",
        description: "Search unsent drafts, preview their text, and jump to the channel.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/draftNavigator/index.tsx",
        authors: &["rot"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "DragFavoriteEmotes",
        name: "DragFavoriteEmotes",
        description: "Allows you to reorder favorite emotes by dragging them.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/dragFavoriteEmotes/index.tsx",
        authors: &["PWall"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "Dragify",
        name: "Dragify",
        description: "Drop users, channels, or servers into chat to insert mentions or invites.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/dragify/index.tsx",
        authors: &["justjxke"],
        default_on: false,
        settings: &[
            Setting {
                key: "userOutput",
                label: "User Drop Output",
                description: "What to insert when dropping a user onto the message composer.",
                kind: Kind::Select {
                    options: &[
                        ("Mention (<@ID>)", Lit::Str("mention")),
                        ("User ID", Lit::Str("id")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "channelOutput",
                label: "Channel Drop Output",
                description: "What to insert when dropping a channel onto the message composer.",
                kind: Kind::Select {
                    options: &[
                        ("Mention (<#ID>)", Lit::Str("mention")),
                        ("Channel link", Lit::Str("link")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "inviteExpireAfter",
                label: "Invite Expiration",
                description: "Expiration duration used when creating an invite by dropping a server.",
                kind: Kind::Select {
                    options: &[
                        ("Never", Lit::Int(0)),
                        ("30 minutes", Lit::Int(1800)),
                        ("1 hour", Lit::Int(3600)),
                        ("6 hours", Lit::Int(21600)),
                        ("12 hours", Lit::Int(43200)),
                        ("1 day", Lit::Int(86400)),
                        ("7 days", Lit::Int(604800)),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "inviteMaxUses",
                label: "Invite Max Uses",
                description: "Maximum uses allowed for an invite created by dropping a server.",
                kind: Kind::Select {
                    options: &[
                        ("No limit", Lit::Int(0)),
                        ("1 use", Lit::Int(1)),
                        ("5 uses", Lit::Int(5)),
                        ("10 uses", Lit::Int(10)),
                        ("25 uses", Lit::Int(25)),
                        ("50 uses", Lit::Int(50)),
                        ("100 uses", Lit::Int(100)),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "inviteTemporaryMembership",
                label: "Temporary Membership",
                description: "Grant temporary membership for invites created by dropping a server.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "reuseExistingInvites",
                label: "Reuse Existing Invites",
                description: "Prefer reusing an existing invite on the target channel before creating a new one.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "allowChatBodyDrop",
                label: "Allow Chat Body Drop",
                description: "Also accept Dragify drops anywhere over the message list.",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "DuplicateCategory",
        name: "DuplicateCategory",
        description: "Adds an option to duplicate a category with the same permissions.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/duplicateCategory/index.tsx",
        authors: &["lethied"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "EquibopStreamFixes",
        name: "EquibopStreamFixes",
        description: "Tries to fix stream quality on Equibop by patching Discord's encoder and quality restrictions.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/equibopStreamFixes.equibop/index.tsx",
        authors: &["creations"],
        default_on: false,
        settings: &[
            Setting {
                key: "unlockQualityOptions",
                label: "Unlock Quality Options",
                description: "Unlock stream quality options regardless of Nitro status",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "removeResolutionCap",
                label: "Remove Resolution Cap",
                description: "Allow resolutions above 720p at 60fps",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "forceEncoderSettings",
                label: "Force Encoder Settings",
                description: "Force encoder to use configured resolution/fps",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "preventDownscale",
                label: "Prevent Downscale",
                description: "Prevent Discord from downscaling stream resolution",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "keyframeInterval",
                label: "Keyframe Interval (ms)",
                description: "Keyframe interval in ms (0 = encoder default, 5000 = every 5s)",
                kind: Kind::Number {
                    default: 5000.,
                    min: 0.,
                    max: 60000.,
                    step: 500.,
                },
            },
            Setting {
                key: "minBitrate",
                label: "Min Bitrate (kbps)",
                description: "Minimum encoder bitrate in kbps",
                kind: Kind::Number {
                    default: 500.,
                    min: 100.,
                    max: 20000.,
                    step: 50.,
                },
            },
            Setting {
                key: "raiseBitrateCaps",
                label: "Raise Bitrate Caps",
                description: "Raise default desktop bitrate caps (600kbps target -> 10Mbps, 3.5Mbps max -> 40Mbps)",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "preventFramerateReduction",
                label: "Prevent Framerate Reduction",
                description: "Prevent Discord from reducing stream framerate when not speaking",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "bitsPerPixelPct",
                label: "Bits Per Pixel (%)",
                description: "Bits per pixel percentage for target bitrate (8 = 0.08 bpp, 12 = 0.12bpp)",
                kind: Kind::Number {
                    default: 8.,
                    min: 1.,
                    max: 50.,
                    step: 1.,
                },
            },
        ],
    },
    Def {
        id: "EquicordToolbox",
        name: "EquicordToolbox",
        description: "Adds a toolbox button in the channel header with plugin quick actions and toggles.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/equicordToolbox/index.tsx",
        authors: &["V", "AutumnVN"],
        default_on: false,
        settings: &[Setting {
            key: "showPluginMenu",
            label: "Show Plugin Menu",
            description: "Include an inline plugin toggle list inside the toolbox menu.",
            kind: Kind::Switch { default: true },
        }],
    },
    Def {
        id: "Equissant",
        name: "Equissant",
        description: "Plays a croissant sound every specified number of clicks.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/equissant/index.ts",
        authors: &["SomeAspy", "thororen"],
        default_on: false,
        settings: &[Setting {
            key: "amount",
            label: "Click Threshold",
            description: "Number of window clicks before triggering the croissant sound.",
            kind: Kind::Number {
                default: 10.,
                min: 1.,
                max: 1000.,
                step: 1.,
            },
        }],
    },
    Def {
        id: "EquiTweaks",
        name: "EquiTweaks",
        description: "A collection of small tweaks and fixes for Discord.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/equiTweaks/index.tsx",
        authors: &[
            "thororen",
            "verticalsync.",
            "hs50",
            "Key",
            "SerStars",
            "mja00",
            "omaw",
            "Samwich",
            "AutumnVN",
            "August (auggeeo)",
            "secp192k1",
            "tie",
            "ItzMeShadow999",
            "luqenov",
            "lethied",
        ],
        default_on: false,
        settings: &[
            Setting {
                key: "noMirroredCamera",
                label: "No Mirrored Camera",
                description: "Keep your own camera preview unmirrored instead of flipping horizontally.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "removeActivitySection",
                label: "Remove Activity Section",
                description: "Hide the Active Now activity feed from Friends Home and voice cards.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "showYourOwnActivityButtons",
                label: "Show Own Activity Buttons",
                description: "Render interactive buttons on your own RPC activity card.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "refreshSlashCommands",
                label: "Refresh Slash Commands",
                description: "Expose a quick action to refresh cached application slash commands.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "forceRoleIcon",
                label: "Force Role Icons",
                description: "Display role icons beside names even in compact message display mode.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "accountStandingButton",
                label: "Account Standing Button",
                description: "Show a quick Account Standing shortcut button in Account settings.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "restoreFileDownloadButton",
                label: "Restore File Download Button",
                description: "Keep the direct attachment download button permanently visible on file cards.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "noBulletPoints",
                label: "No Bullet Points",
                description: "Render markdown list items without visual bullet markers.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "noModalAnimation",
                label: "No Modal Animation",
                description: "Disable scale and opacity animations on full-window layers and modals.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "disableAdoptTagPrompt",
                label: "Disable Adopt Tag Prompt",
                description: "Hide prompts inviting you to adopt server tags.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "disableHolidayNotifications",
                label: "Disable Holiday Notifications",
                description: "Disable seasonal holiday soundpack overrides and holiday alerts.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "jsonGateway",
                label: "JSON Gateway Mode",
                description: "Prefer JSON-formatted gateway inspection/compatibility mode where applicable.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "hideVoiceIndicatorForMutedChannels",
                label: "Hide Muted Voice Indicators",
                description: "Hide voice activity badges for muted channels and servers.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "noOnboarding",
                label: "Bypass Member Onboarding",
                description: "Do not block server channels behind incomplete member onboarding prompts.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "removeChannelSuggestions",
                label: "Remove Channel Suggestions",
                description: "Hide server suggested/recommended channel prompts in the sidebar.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "showAllBadges",
                label: "Show All Badges",
                description: "Display all user profile badges without collapsing into an overflow pill.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "gifPickerTyping",
                label: "GIF Picker Typing",
                description: "Preserve typing state cues while browsing in the GIF picker.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "enableAutoCorrect",
                label: "Enable Auto Correct",
                description: "Allow spellcheck auto-correction of misspelled words in the message composer.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "autoCorrect",
                label: "Auto Correct on Word Boundary",
                description: "Automatically replace misspelled words with the top dictionary suggestion on Space/Enter.",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "ExitSounds",
        name: "ExitSounds",
        description: "Play soundboard sounds when you disconnect from voice.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/exitSounds/index.tsx",
        authors: &["prism"],
        default_on: false,
        settings: &[
            Setting {
                key: "soundGuildId",
                label: "Sound Guild ID",
                description: "Source server ID of the exit sound (0 for default sounds)",
                kind: Kind::Text {
                    default: "",
                    max_len: 32,
                },
            },
            Setting {
                key: "soundId",
                label: "Sound ID",
                description: "Soundboard sound ID played when leaving a voice channel",
                kind: Kind::Text {
                    default: "",
                    max_len: 32,
                },
            },
        ],
    },
    Def {
        id: "Experiments",
        name: "Experiments",
        description: "Enable Access to Experiments & other dev-only features in Discord!",
        origin: Origin::Vencord,
        source: "src/plugins/experiments/index.tsx",
        authors: &["Megumin", "V", "Nickyux", "BanTheNons", "Nuckyz"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "ExportMessages",
        name: "ExportMessages",
        description: "Allows you to export any message to a file.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/exportMessages/index.tsx",
        authors: &["veygax", "dat_insanity"],
        default_on: false,
        settings: &[
            Setting {
                key: "openFileAfterExport",
                label: "Open File After Export",
                description: "Open the exported file after saving.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "exportContacts",
                label: "Export Contacts",
                description: "Add an Export Contacts button to the Friends header.",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "ExpressionCloner",
        name: "ExpressionManager",
        description: "Clone Emotes & Stickers. Adds context menu options to quickly clone, edit, or delete them. Also adds Copy & Save options for stickers",
        origin: Origin::Vencord,
        source: "src/plugins/expressionManager/index.tsx",
        authors: &["V", "Nuckyz", "Amelia", "sadan"],
        default_on: false,
        settings: &[
            Setting {
                key: "editAndDelete",
                label: "Edit And Delete",
                description: "Add \"Edit\" and \"Delete\" options to the expression picker context menu",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "stickerCopyAndOpen",
                label: "Sticker Copy And Open",
                description: "Add \"Copy Sticker Link\" and \"Open Sticker Link\" options to the sticker context menu",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "recents",
                label: "Recents",
                description: "Add \"Remove from Recents\" option to the context menu of frequently used expressions",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "FakeNitro",
        name: "FakeNitro",
        description: "Allows you to send fake emojis/stickers, use nitro themes, and stream in nitro quality",
        origin: Origin::Vencord,
        source: "src/plugins/fakeNitro/index.tsx",
        authors: &[
            "ArjixWasTaken",
            "D3SOX",
            "V",
            "fawn",
            "Captain",
            "Nuckyz",
            "AutumnVN",
            "sadan",
        ],
        default_on: false,
        settings: &[
            Setting {
                key: "enableEmojiBypass",
                label: "Emoji bypass",
                description: "Allows sending fake emojis (also bypasses missing permission to use custom emojis)",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "emojiSize",
                label: "Emoji size",
                description: "Size of the emojis when sending",
                kind: Kind::Select {
                    options: MEDIA_SIZES,
                    default: 2,
                },
            },
            Setting {
                key: "transformEmojis",
                label: "Transform emojis",
                description: "Whether to transform fake emojis into real ones",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "enableStickerBypass",
                label: "Sticker bypass",
                description: "Allows sending fake stickers (also bypasses missing permission to use stickers)",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "stickerSize",
                label: "Sticker size",
                description: "Size of the stickers when sending",
                kind: Kind::Select {
                    options: MEDIA_SIZES,
                    default: 7,
                },
            },
            Setting {
                key: "transformStickers",
                label: "Transform stickers",
                description: "Whether to transform fake stickers into real ones",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "transformCompoundSentence",
                label: "Transform compound sentences",
                description: "Whether to transform fake stickers and emojis in compound sentences (sentences with more content than just the fake emoji or sticker link)",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "enableStreamQualityBypass",
                label: "Stream quality bypass",
                description: "Every Go Live resolution and frame rate, Source and 1440p 60 included, whatever the account and the server's boosts.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "useStickerHyperLinks",
                label: "Sticker hyperlinks",
                description: "Whether to use hyperlinks when sending fake stickers",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "useEmojiHyperLinks",
                label: "Emoji hyperlinks",
                description: "Whether to use hyperlinks when sending fake emojis",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "hyperLinkText",
                label: "Hyperlink text",
                description: "What text the hyperlink should use. {{NAME}} will be replaced with the emoji/sticker name.",
                kind: Kind::Text {
                    default: "{{NAME}}",
                    max_len: 200,
                },
            },
            Setting {
                key: "disableEmbedPermissionCheck",
                label: "No embed permission check",
                description: "Whether to disable the embed permission check when sending fake emojis and stickers",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "FakeProfileThemes",
        name: "FakeProfileThemes",
        description: "Allows profile theming by hiding the colors in your bio thanks to invisible 3y3 encoding",
        origin: Origin::Vencord,
        source: "src/plugins/fakeProfileThemes/index.tsx",
        authors: &["Alyxia Sother", "Remty"],
        default_on: false,
        settings: &[Setting {
            key: "nitroFirst",
            label: "Color Source Priority",
            description: "Which profile theme source wins when both Nitro and 3y3 colors exist",
            kind: Kind::Select {
                options: &[
                    ("Nitro colors first", Lit::Bool(true)),
                    ("Fake 3y3 colors first", Lit::Bool(false)),
                ],
                default: 0,
            },
        }],
    },
    Def {
        id: "FastDeleteChannels",
        name: "FastDeleteChannels",
        description: "Shows a quick trash icon on channel rows while holding the configured keybind.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/fastDeleteChannels/index.tsx",
        authors: &["thororen"],
        default_on: false,
        settings: &[
            Setting {
                key: "keyBind",
                label: "Keybind",
                description: "The key code to hold (e.g. KeyZ, Delete).",
                kind: Kind::Text {
                    default: "KeyZ",
                    max_len: 32,
                },
            },
            Setting {
                key: "reqCtrl",
                label: "Require Ctrl",
                description: "Require Ctrl to be held.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "reqShift",
                label: "Require Shift",
                description: "Require Shift to be held.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "reqAlt",
                label: "Require Alt",
                description: "Require Alt to be held.",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "FavoriteAnything",
        name: "FavoriteAnything",
        description: "Allows favoriting any attachment or file and accessing them in the expression picker.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/favoriteAnything/index.tsx",
        authors: &["Davri", "nin0dev"],
        default_on: false,
        settings: &[Setting {
            key: "localThumbnails",
            label: "Local thumbnails",
            description: "Render media thumbnails locally instead of remote unfurl previews.",
            kind: Kind::Switch { default: false },
        }],
    },
    Def {
        id: "FavoriteEmojiFirst",
        name: "FavoriteEmojiFirst",
        description: "Puts your favorite emoji first in the emoji autocomplete and also has emoji alias.",
        origin: Origin::Vencord,
        source: "src/plugins/favEmojiFirst/index.tsx",
        authors: &["Syncxv", "V", "justjxke"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "FileUpload",
        name: "FileUpload",
        description: "Upload files to hosting services like Zipline, Nest, S3, and WebDAV",
        origin: Origin::Equicord,
        source: "src/equicordplugins/fileUpload/index.tsx",
        authors: &["creations", "keircn", "ScattrdBlade"],
        default_on: false,
        settings: &[
            Setting {
                key: "serviceType",
                label: "Upload Service",
                description: "Selected uploader service",
                kind: Kind::Select {
                    options: &[
                        ("Zipline", Lit::Str("zipline")),
                        ("E-Z Host", Lit::Str("ezhost")),
                        ("Nest", Lit::Str("nest")),
                        ("Encrypting.host", Lit::Str("encryptinghost")),
                        ("S3-Compatible", Lit::Str("s3")),
                        ("Catbox.moe", Lit::Str("catbox")),
                        ("0x0.st", Lit::Str("0x0")),
                        ("Litterbox", Lit::Str("litterbox")),
                        ("GoFile", Lit::Str("gofile")),
                        ("tmpfiles.org", Lit::Str("tmpfiles")),
                        ("buzzheavier.com", Lit::Str("buzzheavier")),
                        ("temp.sh", Lit::Str("tempsh")),
                        ("filebin.net", Lit::Str("filebin")),
                        ("PixelVault", Lit::Str("pixelvault")),
                        ("PixelDrain", Lit::Str("pixeldrain")),
                        ("ShareX Custom Uploader", Lit::Str("sharex")),
                        ("WebDAV (Nextcloud/Owncloud)", Lit::Str("webdav")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "serviceUrl",
                label: "Zipline Service URL",
                description: "Zipline service URL",
                kind: Kind::Text {
                    default: "",
                    max_len: 512,
                },
            },
            Setting {
                key: "ziplineStripExtension",
                label: "Strip file extension",
                description: "Strip file extension",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "ziplineOriginalName",
                label: "Keep original file name",
                description: "Keep original file name",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "folderId",
                label: "Zipline Folder ID",
                description: "Optional Zipline folder ID",
                kind: Kind::Text {
                    default: "",
                    max_len: 128,
                },
            },
            Setting {
                key: "encryptingHostUrlStyle",
                label: "Encrypting.host URL Style",
                description: "Encrypting.host URL style",
                kind: Kind::Select {
                    options: &[
                        ("Query", Lit::Str("query")),
                        ("Param", Lit::Str("param")),
                        ("Fake Link", Lit::Str("fakelink")),
                        ("Embed", Lit::Str("embed")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "encryptingHostDomains",
                label: "Encrypting.host Domains",
                description: "Encrypting.host domains JSON list",
                kind: Kind::Text {
                    default: "[\"offensive\"]",
                    max_len: 512,
                },
            },
            Setting {
                key: "encryptingHostTitle",
                label: "Encrypting.host Title",
                description: "Optional Encrypting.host embed title",
                kind: Kind::Text {
                    default: "",
                    max_len: 256,
                },
            },
            Setting {
                key: "encryptingHostColor",
                label: "Encrypting.host Color",
                description: "Optional Encrypting.host embed color",
                kind: Kind::Text {
                    default: "",
                    max_len: 32,
                },
            },
            Setting {
                key: "encryptingHostFakelink",
                label: "Encrypting.host Fake Link",
                description: "Optional Encrypting.host fake link",
                kind: Kind::Text {
                    default: "",
                    max_len: 512,
                },
            },
            Setting {
                key: "s3Endpoint",
                label: "S3 Endpoint",
                description: "S3-compatible endpoint URL",
                kind: Kind::Text {
                    default: "",
                    max_len: 512,
                },
            },
            Setting {
                key: "s3Bucket",
                label: "S3 Bucket",
                description: "S3 bucket name",
                kind: Kind::Text {
                    default: "",
                    max_len: 256,
                },
            },
            Setting {
                key: "s3Region",
                label: "S3 Region",
                description: "S3 region (use auto for R2)",
                kind: Kind::Text {
                    default: "auto",
                    max_len: 64,
                },
            },
            Setting {
                key: "s3PublicUrl",
                label: "S3 Public URL",
                description: "Optional public base URL",
                kind: Kind::Text {
                    default: "",
                    max_len: 512,
                },
            },
            Setting {
                key: "s3Prefix",
                label: "S3 Prefix",
                description: "Optional S3 object key prefix",
                kind: Kind::Text {
                    default: "",
                    max_len: 256,
                },
            },
            Setting {
                key: "s3ForcePathStyle",
                label: "Path-style S3 URLs",
                description: "Use path-style S3 URLs",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "litterboxExpiry",
                label: "Litterbox Retention",
                description: "Litterbox retention window",
                kind: Kind::Select {
                    options: &[
                        ("1 hour", Lit::Str("1h")),
                        ("12 hours", Lit::Str("12h")),
                        ("24 hours", Lit::Str("24h")),
                        ("72 hours", Lit::Str("72h")),
                    ],
                    default: 2,
                },
            },
            Setting {
                key: "disableFallbacks",
                label: "Disable Fallbacks",
                description: "Disable fallback upload services",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "autoSend",
                label: "Auto Send",
                description: "Insert uploaded URL in chat input",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "autoFormat",
                label: "Auto Format",
                description: "Wrap inserted URL in angle brackets",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "bypassDiscordUpload",
                label: "Bypass Discord Uploads",
                description: "Bypass Discord uploads and use FileUpload instead.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "bypassDiscordUploadOnlyOverLimit",
                label: "Only Over Size Limit",
                description: "Only use FileUpload if the file(s) exceed the file size limit.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "customDiscordFileSizeLimitMB",
                label: "Manual Discord Size Limit (MB)",
                description: "Manual Discord file size limit in MB. 0 means automatic detection.",
                kind: Kind::Number {
                    default: 0.,
                    min: 0.,
                    max: 4096.,
                    step: 1.,
                },
            },
            Setting {
                key: "fallbackOrder",
                label: "Fallback Order",
                description: "Fallback uploader order",
                kind: Kind::Text {
                    default: "gofile,pixeldrain,tmpfiles,catbox,0x0,litterbox,buzzheavier,tempsh,filebin",
                    max_len: 512,
                },
            },
            Setting {
                key: "uploadTimeoutMs",
                label: "Upload Timeout (ms)",
                description: "Upload timeout in milliseconds",
                kind: Kind::Number {
                    default: 300000.,
                    min: 5000.,
                    max: 1800000.,
                    step: 1000.,
                },
            },
            Setting {
                key: "stripQueryParams",
                label: "Strip Query Params",
                description: "Strip query params from uploaded URLs",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "embedProxyEnabled",
                label: "Embed Video Proxy",
                description: "Proxy uploaded video links through an embed helper service.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "embedProxyService",
                label: "Embed Proxy Service",
                description: "Embed helper service to wrap uploaded video links.",
                kind: Kind::Select {
                    options: &[
                        ("CORS Proxy", Lit::Str("cors")),
                        ("discord.nfp.is", Lit::Str("nfp")),
                    ],
                    default: 1,
                },
            },
            Setting {
                key: "apngToGif",
                label: "Convert APNG to GIF",
                description: "Convert APNG uploads to GIF",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "preserveOriginalFilename",
                label: "Preserve Original Filename",
                description: "Preserve the original filename when uploading.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "autoCopy",
                label: "Auto Copy URL",
                description: "Auto copy upload URL",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "autoUploadPastedFiles",
                label: "Auto-Upload Pasted Files",
                description: "Automatically upload files from clipboard to image host when pasting in chat input.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "webdavUrl",
                label: "WebDAV URL",
                description: "WebDAV server URL",
                kind: Kind::Text {
                    default: "",
                    max_len: 512,
                },
            },
            Setting {
                key: "webdavUsername",
                label: "WebDAV Username",
                description: "WebDAV username",
                kind: Kind::Text {
                    default: "",
                    max_len: 128,
                },
            },
            Setting {
                key: "webdavDirectory",
                label: "WebDAV Directory",
                description: "Optional subdirectory on the WebDAV server",
                kind: Kind::Text {
                    default: "",
                    max_len: 256,
                },
            },
            Setting {
                key: "webdavServerType",
                label: "WebDAV Server Type",
                description: "WebDAV server type",
                kind: Kind::Select {
                    options: &[
                        ("Nextcloud", Lit::Str("nextcloud")),
                        ("ownCloud", Lit::Str("owncloud")),
                        ("Generic WebDAV", Lit::Str("generic")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "webdavShareType",
                label: "WebDAV Share Format",
                description: "WebDAV share link format",
                kind: Kind::Select {
                    options: &[
                        ("Share Page", Lit::Str("share-page")),
                        ("Direct Download", Lit::Str("direct-download")),
                        ("Markdown Link", Lit::Str("markdown")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "uploadAllowedFileTypes",
                label: "Allowed File Types",
                description: "Comma-separated list of allowed file extensions (e.g. png,jpg,gif,mp4). Leave empty to allow all files.",
                kind: Kind::Text {
                    default: "",
                    max_len: 512,
                },
            },
        ],
    },
    Def {
        id: "FindReply",
        name: "FindReply",
        description: "Jumps to the earliest reply to a message in a channel.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/findReply/index.tsx",
        authors: &["newwares"],
        default_on: false,
        settings: &[
            Setting {
                key: "includePings",
                label: "Include Pings",
                description: "Will also search for messages that @ the author directly.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "includeAuthor",
                label: "Include Author",
                description: "Will also search for messages that reply to the author in general, not just that exact message.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "hideButtonIfNoReply",
                label: "Hide Button If No Reply",
                description: "Hides the button if there are no replies to the message.",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "FixCodeblockGap",
        name: "FixCodeblockGap",
        description: "Removes the gap between codeblocks and text below it",
        origin: Origin::Vencord,
        source: "src/plugins/fixCodeblockGap/index.ts",
        authors: &["Grzesiek11"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "FixFileExtensions",
        name: "FixFileExtensions",
        description: "Fixes file extensions by renaming them to a compatible supported format if possible",
        origin: Origin::Vencord,
        source: "src/plugins/fixFileExtensions/index.tsx",
        authors: &["thororen"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "FixImagesQuality",
        name: "FixImagesQuality",
        description: "Improves quality of images by loading them at their original resolution.",
        origin: Origin::Vencord,
        source: "src/plugins/fixImagesQuality/index.tsx",
        authors: &["Nuckyz", "V"],
        default_on: false,
        settings: &[Setting {
            key: "originalImagesInChat",
            label: "Original images in chat",
            description: "Also load the original image in chat. Animated images then always play, and it may be slow.",
            kind: Kind::Switch { default: false },
        }],
    },
    Def {
        id: "FixSpotifyEmbeds",
        name: "FixSpotifyEmbeds",
        description: "Allows you to set a custom volume for Spotify embeds.",
        origin: Origin::Vencord,
        source: "src/plugins/fixSpotifyEmbeds.desktop/index.tsx",
        authors: &["Ven"],
        default_on: false,
        settings: &[Setting {
            key: "volume",
            label: "Spotify Embed Volume",
            description: "The volume percentage to set for Spotify embeds (0-100).",
            kind: Kind::Number {
                default: 10.0,
                min: 0.0,
                max: 100.0,
                step: 1.0,
            },
        }],
    },
    Def {
        id: "FixYoutubeEmbeds",
        name: "FixYoutubeEmbeds",
        description: "Bypasses youtube videos being blocked from display on Discord (for example by UMG)",
        origin: Origin::Vencord,
        source: "src/plugins/betterYoutubeEmbeds.desktop/index.tsx",
        authors: &["coolelectronics", "lillith <3", "V", "arHSM"],
        default_on: false,
        settings: &[
            Setting {
                key: "fixBlockedEmbeds",
                label: "Fix Blocked Embeds",
                description: "Restore videos blocked from displaying in Discord, for example by UMG",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "blockAds",
                label: "Block Ads",
                description: "Blocks ads in YouTube embeds and WatchTogether. Video may take some seconds to load, due to YouTube's anti-ad measures",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "youtubeDescription",
                label: "Youtube Description",
                description: "Adds descriptions to youtube video embeds",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "FollowVoiceUser",
        name: "FollowVoiceUser",
        description: "Follow a friend in voice chat.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/followVoiceUser/index.tsx",
        authors: &["TheArmagan"],
        default_on: false,
        settings: &[
            Setting {
                key: "onlyWhenInVoice",
                label: "Only When In Voice",
                description: "Only follow the user when you are in a voice channel",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "leaveWhenUserLeaves",
                label: "Leave When User Leaves",
                description: "Leave the voice channel when the user leaves.",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "FontLoader",
        name: "FontLoader",
        description: "Loads any font from Google Fonts",
        origin: Origin::Equicord,
        source: "src/equicordplugins/fontLoader/index.tsx",
        authors: &["vMohammad"],
        default_on: false,
        settings: &[
            Setting {
                key: "selectedFont",
                label: "Selected Font",
                description: "Google Font family currently applied to the app UI.",
                kind: Kind::Text {
                    default: "",
                    max_len: 128,
                },
            },
            Setting {
                key: "applyOnCodeBlocks",
                label: "Apply On Code Blocks",
                description: "Also apply the loaded font family to monospace code blocks.",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "FrequentQuickSwitcher",
        name: "FrequentQuickSwitcher",
        description: "Rewrites and filters the quick switcher results to be your most frequent channels",
        origin: Origin::Equicord,
        source: "src/equicordplugins/frequentQuickSwitcher/index.tsx",
        authors: &["Samwich"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "FriendCodes",
        name: "FriendCodes",
        description: "Generate, copy, and revoke friend codes directly from the Add Friend tab.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/friendCodes/index.tsx",
        authors: &["HypedDomi"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "FriendInvites",
        name: "FriendInvites",
        description: "Create and manage friend invite links via slash commands (/create friend invite, /view friend invites, /revoke friend invites).",
        origin: Origin::Vencord,
        source: "src/plugins/friendInvites/index.ts",
        authors: &["afn", "Dziurwa"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "FriendshipRanks",
        name: "FriendshipRanks",
        description: "Adds badges showcasing how long you have been friends with a user for",
        origin: Origin::Equicord,
        source: "src/equicordplugins/friendshipRanks/index.tsx",
        authors: &["Samwich", "luca.beyer"],
        default_on: false,
        settings: &[Setting {
            key: "showFriendsInChat",
            label: "Show Friends In Chat",
            description: "Show friendship rank icon next to friend names in chat.",
            kind: Kind::Switch { default: false },
        }],
    },
    Def {
        id: "FriendTags",
        name: "FriendTags",
        description: "Allows you to filter by custom tags in the quick switcher by starting a search with &",
        origin: Origin::Equicord,
        source: "src/equicordplugins/friendTags/index.tsx",
        authors: &["Samwich"],
        default_on: false,
        settings: &[Setting {
            key: "tagConfiguration",
            label: "Tags",
            description: "Manage custom friend tag groups for &tag Quick Switcher search.",
            kind: Kind::List {
                fields: FRIEND_TAG_FIELDS,
                defaults: &[],
                trailing_empty: true,
                object_key: None,
            },
        }],
    },
    Def {
        id: "FullSearchContext",
        name: "FullSearchContext",
        description: "Makes the message context menu in message search results have all options you'd expect",
        origin: Origin::Vencord,
        source: "src/plugins/fullSearchContext/index.tsx",
        authors: &["V", "Syncxv"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "FullVCPFP",
        name: "FullVCPFP",
        description: "Makes avatars take up the entire vc tile",
        origin: Origin::Equicord,
        source: "src/equicordplugins/fullVcPfp/index.tsx",
        authors: &["mochie"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "GameActivityToggle",
        name: "GameActivityToggle",
        description: "Adds a button next to the mic and deafen button to toggle game activity. Right click it to \
                      toggle Spotify activity.",
        origin: Origin::Vencord,
        source: "src/plugins/gameActivityToggle/index.tsx",
        authors: &["Nuckyz", "RuukuLada"],
        default_on: false,
        settings: &[
            Setting {
                key: "oldIcon",
                label: "Old icon",
                description: "Use the old icon style before Discord icon redesign",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "location",
                label: "Location",
                description: "Where to show the game activity toggle button",
                kind: Kind::Select {
                    options: &[
                        ("Next to Mute/Deafen", Lit::Str("PANEL")),
                        ("Equicord Toolbox", Lit::Str("TOOLBOX")),
                    ],
                    default: 0,
                },
            },
        ],
    },
    Def {
        id: "Ghosted",
        name: "Ghosted",
        description: "A cute ghost will appear if you don't answer their DMs",
        origin: Origin::Equicord,
        source: "src/equicordplugins/ghosted/index.tsx",
        authors: &["Vei", "sadan", "justjxke", "i am me"],
        default_on: false,
        settings: &[
            Setting {
                key: "showIndicator",
                label: "Show Indicator",
                description: "Show ghosted DM counter button on the server rail",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showDmIcons",
                label: "Show DM Icons",
                description: "Show ghost badge on unanswered DM rows",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "ignoreGroupDms",
                label: "Ignore Group DMs",
                description: "Exclude group DMs from ghost detection",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "exemptedChannels",
                label: "Exempted Channels",
                description: "Comma-separated channel IDs excluded from ghost detection",
                kind: Kind::Text {
                    default: "",
                    max_len: 4000,
                },
            },
            Setting {
                key: "ignoreBots",
                label: "Ignore Bots",
                description: "Ignore DM channels with bots and apps",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "maxInactiveTimeMs",
                label: "Max Inactive Time",
                description: "Stop marking a DM ghosted after this much inactivity",
                kind: Kind::Select {
                    options: GHOSTED_INACTIVE_TIMES,
                    default: 0,
                },
            },
        ],
    },
    Def {
        id: "GifCollections",
        name: "GifCollections",
        description: "Allows you to create collections of gifs.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/gifCollections/index.tsx",
        authors: &["creations"],
        default_on: false,
        settings: &[
            Setting {
                key: "itemPrefix",
                label: "Item Prefix",
                description: "ID prefix used for saved GIF collection items.",
                kind: Kind::Text {
                    default: "gc-item:",
                    max_len: 32,
                },
            },
            Setting {
                key: "collectionPrefix",
                label: "Collection Prefix",
                description: "Storage prefix for GIF collection names.",
                kind: Kind::Text {
                    default: "gc:",
                    max_len: 32,
                },
            },
            Setting {
                key: "onlyShowCollections",
                label: "Only Show Collections",
                description: "Hide Discord trending/category tiles in the GIF picker and show only your collections.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "stopWarnings",
                label: "Skip Delete Confirmations",
                description: "Delete collections and GIFs immediately without confirmation prompts.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "showCopyImageLink",
                label: "Show Copy Image Link",
                description: "Add a Copy Image Link item to GIF context menus.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "preventDuplicates",
                label: "Prevent Duplicates",
                description: "Block adding the same GIF URL to a collection more than once.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "defaultEmptyCollectionImage",
                label: "Empty Collection Cover URL",
                description: "Fallback cover image shown for empty collections.",
                kind: Kind::Text {
                    default: "https://c.tenor.com/YEG33HsLEaIAAAAC/parksandrec-oops.gif",
                    max_len: 512,
                },
            },
            Setting {
                key: "collectionsSortType",
                label: "Sort Type",
                description: "Sort collections by Name (1), Date Created (2), or Date Modified (3).",
                kind: Kind::Number {
                    default: 1.0,
                    min: 1.0,
                    max: 3.0,
                    step: 1.0,
                },
            },
            Setting {
                key: "collectionsSortOrder",
                label: "Sort Order",
                description: "Collection sort order.",
                kind: Kind::Select {
                    options: &[
                        ("Ascending", Lit::Str("asc")),
                        ("Descending", Lit::Str("desc")),
                    ],
                    default: 0,
                },
            },
        ],
    },
    Def {
        id: "GifMaker",
        name: "GifMaker",
        description: "Create and caption GIFs from any media in chat or the GIF picker.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/gifMaker/index.tsx",
        authors: &["Leon135", "Benjii"],
        default_on: false,
        settings: &[
            Setting {
                key: "lastWidth",
                label: "Last Width",
                description: "The width the last GIF was made at",
                kind: Kind::Number {
                    default: 256.,
                    min: 32.,
                    max: 1024.,
                    step: 1.,
                },
            },
            Setting {
                key: "lastHeight",
                label: "Last Height",
                description: "The height the last GIF was made at",
                kind: Kind::Number {
                    default: 256.,
                    min: 32.,
                    max: 1024.,
                    step: 1.,
                },
            },
            Setting {
                key: "lastCaptionMode",
                label: "Last Caption Mode",
                description: "The caption the last GIF was made with",
                kind: Kind::Select {
                    options: &[
                        ("None", Lit::Str("none")),
                        ("Caption", Lit::Str("caption")),
                        ("Bubble", Lit::Str("speechbubble")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "lastCaptionText",
                label: "Last Caption Text",
                description: "The caption's text the last GIF was made with",
                kind: Kind::Text {
                    default: "",
                    max_len: 500,
                },
            },
            Setting {
                key: "lastCaptionSize",
                label: "Last Caption Size",
                description: "The caption's font size the last GIF was made with",
                kind: Kind::Number {
                    default: 40.,
                    min: 10.,
                    max: 100.,
                    step: 1.,
                },
            },
            Setting {
                key: "lastBubbleTipBase",
                label: "Last Bubble Tip Base",
                description: "Where the bubble's tip started on the last GIF",
                kind: Kind::Number {
                    default: 0.1,
                    min: 0.,
                    max: 0.8,
                    step: 0.01,
                },
            },
            Setting {
                key: "maxWidth",
                label: "Max Width",
                description: "Maximum auto-fit width.",
                kind: Kind::Number {
                    default: 1024.,
                    min: 32.,
                    max: 4096.,
                    step: 1.,
                },
            },
            Setting {
                key: "maxHeight",
                label: "Max Height",
                description: "Maximum auto-fit height.",
                kind: Kind::Number {
                    default: 576.,
                    min: 32.,
                    max: 4096.,
                    step: 1.,
                },
            },
        ],
    },
    Def {
        id: "GifPaste",
        name: "GifPaste",
        description: "Picking a GIF puts its link in the message box instead of sending it.",
        origin: Origin::Vencord,
        source: "src/plugins/gifPaste/index.ts",
        authors: &["V"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "GitHubRepos",
        name: "GitHubRepos",
        description: "Displays a user's public GitHub repositories in their profile",
        origin: Origin::Equicord,
        source: "src/equicordplugins/githubRepos/index.tsx",
        authors: &["talhakf", "Panniku", "benjii"],
        default_on: false,
        settings: &[
            Setting {
                key: "showStars",
                label: "Show Repository Stars",
                description: "Show repository stars",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showLanguage",
                label: "Show Repository Language",
                description: "Show repository language",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "GlobalBadges",
        name: "GlobalBadges",
        description: "Adds global badges from other client mods",
        origin: Origin::Equicord,
        source: "src/equicordplugins/globalBadges/index.tsx",
        authors: &["HypedDomi", "wolfieeeeeeee", "thororen", "August (auggeeo)"],
        default_on: false,
        settings: &[
            Setting {
                key: "apiUrl",
                label: "Api Url",
                description: "API to use",
                kind: Kind::Text {
                    default: "https://badges.equicord.org/",
                    max_len: 2000,
                },
            },
            Setting {
                key: "showCustom",
                label: "Show Custom",
                description: "Show Custom Badges",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showNekocord",
                label: "Show Nekocord",
                description: "Show Nekocord Badges",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showReviewDB",
                label: "Show Review D B",
                description: "Show ReviewDB Badges",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showAero",
                label: "Show Aero",
                description: "Show Aero Badges",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showAliucord",
                label: "Show Aliucord",
                description: "Show Aliucord Badges",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showRaincord",
                label: "Show Raincord",
                description: "Show Raincord Badges",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showVelocity",
                label: "Show Velocity",
                description: "Show Velocity Badges",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showEnmity",
                label: "Show Enmity",
                description: "Show Enmity Badges",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showPaicord",
                label: "Show Paicord",
                description: "Show Paicord Badges",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showBunny",
                label: "Show Bunny",
                description: "Show Bunny Badges",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showGooseMod",
                label: "Show Goose Mod",
                description: "Show GooseMod Badges",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showReplugged",
                label: "Show Replugged",
                description: "Show Replugged Badges",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showBetterDiscord",
                label: "Show Better Discord",
                description: "Show BetterDiscord Badges",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showVendroidEnhanced",
                label: "Show Vendroid Enhanced",
                description: "Show Vendroid Enhanced Badges",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showRevenge",
                label: "Show Revenge",
                description: "Show Revenge Badges",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showReCord",
                label: "Show Re Cord",
                description: "Show ReCord Badges",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "GoogleThat",
        name: "GoogleThat",
        description: "Adds a command to send a search engine link.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/googleThat/index.tsx",
        authors: &["Samwich", "krystalskullofficial"],
        default_on: false,
        settings: &[
            Setting {
                key: "hyperlink",
                label: "Hyperlink",
                description: "Send links as markdown hyperlinks with the query as the label.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "embed",
                label: "Embed",
                description: "Allow link embeds instead of wrapping the URL in angle brackets.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "defaultEngine",
                label: "Default Engine",
                description: "The search engine to use.",
                kind: Kind::Select {
                    options: &[
                        ("Google", Lit::Str("Google")),
                        ("Bing", Lit::Str("Bing")),
                        ("Yahoo", Lit::Str("Yahoo")),
                        ("DuckDuckGo", Lit::Str("DuckDuckGo")),
                        ("Baidu", Lit::Str("Baidu")),
                        ("Yandex", Lit::Str("Yandex")),
                        ("Ecosia", Lit::Str("Ecosia")),
                        ("Ask", Lit::Str("Ask")),
                        ("AOL", Lit::Str("AOL")),
                        ("LetMeGoogleThatForYou", Lit::Str("LetMeGoogleThatForYou")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "customEngineURL",
                label: "Custom Engine URL",
                description: "Custom search engine URL prefix overriding Default Engine.",
                kind: Kind::Text {
                    default: "",
                    max_len: 512,
                },
            },
        ],
    },
    Def {
        id: "GreetStickerPicker",
        name: "GreetStickerPicker",
        description: "Allows you to use any greet sticker instead of only the random one by right-clicking the 'Wave to say hi!' button",
        origin: Origin::Vencord,
        source: "src/plugins/greetStickerPicker/index.tsx",
        authors: &["V"],
        default_on: false,
        settings: &[Setting {
            key: "greetMode",
            label: "Greet Mode",
            description: "Choose the greet mode",
            kind: Kind::Select {
                options: &[
                    ("Greet (you can only greet 3 times)", Lit::Str("Greet")),
                    ("Normal Message (you can greet spam)", Lit::Str("Message")),
                ],
                default: 0,
            },
        }],
    },
    Def {
        id: "GuildPickerDumper",
        name: "GuildPickerDumper",
        description: "Context menu to dump and download a server's emojis and stickers.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/guildPickerDumper/index.tsx",
        authors: &["Cortex", "Samwich", "synthxcx", "thororen"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "HideChatButtons",
        name: "HideChatButtons",
        description: "Able to hide the chat buttons.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/hideChatButtons/index.tsx",
        authors: &["iamme"],
        default_on: false,
        settings: &[
            Setting {
                key: "color",
                label: "Color Red When Open",
                description: "Color the toggle button red when open.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "open",
                label: "Opened by Default",
                description: "Keep the chat bar buttons expanded by default.",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "HideMedia",
        name: "HideMedia",
        description: "Hide attachments and embeds for individual messages via hover button.",
        origin: Origin::Vencord,
        source: "src/plugins/hideAttachments/index.tsx",
        authors: &["V", "c0nnorgg"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "HideMessages",
        name: "HideMessages",
        description: "Temporarily hide messages and DMs until you restart.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/hideMessages/index.tsx",
        authors: &["yash"],
        default_on: false,
        settings: &[Setting {
            key: "hidePopoverButton",
            label: "Hide Popover Button",
            description: "Hide the Hide Message button from the message hover toolbar.",
            kind: Kind::Switch { default: false },
        }],
    },
    Def {
        id: "HideServers",
        name: "HideServers",
        description: "Allows you to hide servers from the guild list and quick switcher by right clicking them",
        origin: Origin::Equicord,
        source: "src/equicordplugins/hideServers/index.tsx",
        authors: &["bep", "Panniku"],
        default_on: false,
        settings: &[Setting {
            key: "showIndicator",
            label: "Show Indicator",
            description: "Show menu to unhide servers at the bottom of the list",
            kind: Kind::Switch { default: true },
        }],
    },
    Def {
        id: "HomeTyping",
        name: "HomeTyping",
        description: "Changes the home button to a typing indicator if someone in your dms is typing",
        origin: Origin::Equicord,
        source: "src/equicordplugins/homeTyping/index.tsx",
        authors: &["Samwich"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "HopOn",
        name: "HopOn",
        description: "Hop on! Opens a configurable URL when a message matches a custom regex in the current channel.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/hopOn/index.tsx",
        authors: &["lillith <3"],
        default_on: false,
        settings: &[
            Setting {
                key: "regex",
                label: "Regex",
                description: "Regex to trigger on",
                kind: Kind::Text {
                    default: "hop on (?:fortnite|fn)",
                    max_len: 512,
                },
            },
            Setting {
                key: "url",
                label: "URL",
                description: "URL to open",
                kind: Kind::Text {
                    default: "com.epicgames.launcher://apps/fn%3A4fe75bbc5a674f4f9b356b5c90567da5%3AFortnite?action=launch&silent=true",
                    max_len: 1024,
                },
            },
        ],
    },
    Def {
        id: "Husk",
        name: "Husk",
        description: "Adds Husk button (check settings to change used emoji)",
        origin: Origin::Equicord,
        source: "src/equicordplugins/husk/index.tsx",
        authors: &["nin0dev"],
        default_on: false,
        settings: &[
            Setting {
                key: "findInServer",
                label: "Find in Server",
                description: "Look for a matching emoji in the active server before using the configured ID",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "emojiName",
                label: "Emoji Name",
                description: "Custom emoji name for the reaction button",
                kind: Kind::Text {
                    default: "husk",
                    max_len: 64,
                },
            },
            Setting {
                key: "emojiID",
                label: "Emoji ID",
                description: "Fallback custom emoji ID",
                kind: Kind::Text {
                    default: "1026532993923293184",
                    max_len: 32,
                },
            },
        ],
    },
    Def {
        id: "IdleAutoRestart",
        name: "IdleAutoRestart",
        description: "Automatically restarts the client after being idle for a configurable amount of time, but avoids restarting while you are in VC.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/idleAutoRestart/index.tsx",
        authors: &["SteelTech"],
        default_on: false,
        settings: &[
            Setting {
                key: "isEnabled",
                label: "Auto Restart Enabled",
                description: "Allow automatic restart once the idle threshold is reached",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "idleMinutes",
                label: "Idle Minutes",
                description: "Minutes of inactivity before restarting outside voice calls",
                kind: Kind::Number {
                    default: 30.,
                    min: 5.,
                    max: 240.,
                    step: 5.,
                },
            },
        ],
    },
    Def {
        id: "IgnoreActivities",
        name: "IgnoreActivities",
        description: "Ignore activities from showing up on your status ONLY. You can configure which ones are specifically ignored from the Registered Games and Activities tabs, or use the general settings below",
        origin: Origin::Vencord,
        source: "src/plugins/ignoreActivities/index.tsx",
        authors: &["Nuckyz", "Cookie"],
        default_on: false,
        settings: &[
            Setting {
                key: "listMode",
                label: "List Mode",
                description: "Change the mode of the filter list",
                kind: Kind::Select {
                    options: &[("Whitelist", Lit::Int(0)), ("Blacklist", Lit::Int(1))],
                    default: 0,
                },
            },
            Setting {
                key: "idsList",
                label: "Filter List",
                description: "Comma separated list of activity IDs to filter (Useful for filtering specific RPC activities and CustomRPC",
                kind: Kind::Text {
                    default: "",
                    max_len: 4000,
                },
            },
            Setting {
                key: "ignorePlaying",
                label: "Ignore Playing",
                description: "Ignore all playing activities (These are usually game and RPC activities)",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "ignoreStreaming",
                label: "Ignore Streaming",
                description: "Ignore all streaming activities",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "ignoreListening",
                label: "Ignore Listening",
                description: "Ignore all listening activities (These are usually Spotify activities)",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "ignoreWatching",
                label: "Ignore Watching",
                description: "Ignore all watching activities",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "ignoreCompeting",
                label: "Ignore Competing",
                description: "Ignore all competing activities (These are normally special game activities)",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "IgnoreCalls",
        name: "IgnoreCalls",
        description: "Allows you to ignore calls from specific users or dm groups.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/ignoreCalls/index.tsx",
        authors: &["TheArmagan", "thororen"],
        default_on: false,
        settings: &[Setting {
            key: "permanentlyIgnoredUsers",
            label: "Permanently Ignored Users",
            description: "User IDs (comma + space) who should be permanetly ignored",
            kind: Kind::Text {
                default: "",
                max_len: 4000,
            },
        }],
    },
    Def {
        id: "ImageFilename",
        name: "ImageFilename",
        description: "Display the file name of images & GIFs as a tooltip when hovering over them",
        origin: Origin::Vencord,
        source: "src/plugins/imageFilename/index.ts",
        authors: &["V"],
        default_on: false,
        settings: &[Setting {
            key: "showFullUrl",
            label: "Show Full URL",
            description: "Show the full URL of the image instead of just the file name. Always enabled for GIFs because they usually have no meaningful file name",
            kind: Kind::Switch { default: false },
        }],
    },
    Def {
        id: "ImageLink",
        name: "ImageLink",
        description: "Never hide image links in messages, even if it's the only content",
        origin: Origin::Vencord,
        source: "src/plugins/imageLink/index.ts",
        authors: &["Kyuuhachi", "Sqaaakoi"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "ImageZoom",
        name: "ImageZoom",
        description: "Lets you zoom in to images and gifs. Use scroll wheel to zoom in and shift + scroll wheel to increase lens radius / size",
        origin: Origin::Vencord,
        source: "src/plugins/imageZoom/index.tsx",
        authors: &["Syncxv"],
        default_on: false,
        settings: &[
            Setting {
                key: "saveZoomValues",
                label: "Save Zoom Values",
                description: "Whether to save zoom and lens size values",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "invertScroll",
                label: "Invert Scroll",
                description: "Invert scroll",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "nearestNeighbour",
                label: "Nearest Neighbour",
                description: "Use Nearest Neighbour Interpolation when scaling images",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "square",
                label: "Square",
                description: "Make the lens square",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "zoom",
                label: "Zoom",
                description: "Zoom of the lens",
                kind: Kind::Number {
                    default: 2.,
                    min: 1.,
                    max: 50.,
                    step: 0.1,
                },
            },
            Setting {
                key: "size",
                label: "Size",
                description: "Radius / Size of the lens",
                kind: Kind::Number {
                    default: 100.,
                    min: 50.,
                    max: 1000.,
                    step: 1.,
                },
            },
            Setting {
                key: "zoomSpeed",
                label: "Zoom Speed",
                description: "How fast the zoom / lens size changes",
                kind: Kind::Number {
                    default: 0.5,
                    min: 0.1,
                    max: 5.,
                    step: 0.1,
                },
            },
        ],
    },
    Def {
        id: "ImplicitRelationships",
        name: "ImplicitRelationships",
        description: "Shows your implicit relationships in the Friends tab.",
        origin: Origin::Vencord,
        source: "src/plugins/implicitRelationships/index.ts",
        authors: &["Dolfies"],
        default_on: false,
        settings: &[Setting {
            key: "sortByAffinity",
            label: "Sort by Affinity",
            description: "Whether to sort implicit relationships by their affinity to you.",
            kind: Kind::Switch { default: true },
        }],
    },
    Def {
        id: "Ingtoninator",
        name: "Ingtoninator",
        description: "Suffixes 'ington' to a random word in your message",
        origin: Origin::Equicord,
        source: "src/equicordplugins/ingtoninator/index.tsx",
        authors: &["zyqunix", "BioTomateDE"],
        default_on: false,
        settings: &[
            Setting {
                key: "showIcon",
                label: "Show Icon",
                description: "Show a button to toggle the Ingtoninator plugin",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "isEnabled",
                label: "Enabled",
                description: "Enable or disable the Ingtoninator",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "InRole",
        name: "InRole",
        description: "Know who is in a role with the role context menu or /inrole command (read plugin info!)",
        origin: Origin::Equicord,
        source: "src/equicordplugins/inRole/index.tsx",
        authors: &["nin0dev"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "InstantScreenshare",
        name: "InstantScreenshare",
        description: "Instantly screenshare when joining a voice channel with support for desktop sources, windows, and video input devices (cameras, capture cards)",
        origin: Origin::Equicord,
        source: "src/equicordplugins/instantScreenshare/index.tsx",
        authors: &["HAHALOSAH", "thororen", "mart"],
        default_on: false,
        settings: &[
            Setting {
                key: "includeVideoDevices",
                label: "Include Video Devices",
                description: "Include video input devices (cameras, capture cards) in the source list",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "autoMute",
                label: "Auto Mute",
                description: "Automatically mute your microphone when joining a voice channel",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "autoDeafen",
                label: "Auto Deafen",
                description: "Automatically deafen when joining a voice channel (also mutes you)",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "instantScreenshare",
                label: "Instant Screenshare",
                description: "Enables automatic screenshare feature",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "keybindScreenshare",
                label: "Keybind Screenshare",
                description: "Screenshare by keybind in discord keybind settings",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "focusDiscord",
                label: "Focus Required For Keybind",
                description: "Only start screenshare with keybind when Discord is focused",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "toolboxManagement",
                label: "Enable Instant Screenshare",
                description: "Enable/Disable Instant Screenshare",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "InvisibleChat",
        name: "InvisibleChat",
        description: "Encrypt your Messages in a non-suspicious way!",
        origin: Origin::Equicord,
        source: "src/equicordplugins/invisibleChat.desktop/index.tsx",
        authors: &["SammCheese"],
        default_on: false,
        settings: &[Setting {
            key: "savedPasswords",
            label: "Saved Passwords",
            description: "Comma-separated passwords tried automatically when decrypting messages",
            kind: Kind::Text {
                default: "password, Password",
                max_len: 1000,
            },
        }],
    },
    Def {
        id: "InviteDefaults",
        name: "InviteDefaults",
        description: "Allows you to edit the default values when creating server invites.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/inviteDefaults/index.ts",
        authors: &["VillainsRule"],
        default_on: false,
        settings: &[
            Setting {
                key: "inviteDuration",
                label: "Invite Duration",
                description: "Invite Duration",
                kind: Kind::Select {
                    options: &[
                        ("30 minutes", Lit::Int(1800)),
                        ("1 hour", Lit::Int(3600)),
                        ("6 hours", Lit::Int(21600)),
                        ("12 hours", Lit::Int(43200)),
                        ("1 day", Lit::Int(86400)),
                        ("7 days", Lit::Int(604800)),
                        ("Forever", Lit::Int(0)),
                    ],
                    default: 6,
                },
            },
            Setting {
                key: "maxUses",
                label: "Max Uses",
                description: "Invite Use Count",
                kind: Kind::Select {
                    options: &[
                        ("Infinite", Lit::Int(0)),
                        ("1", Lit::Int(1)),
                        ("5", Lit::Int(5)),
                        ("10", Lit::Int(10)),
                        ("25", Lit::Int(25)),
                        ("50", Lit::Int(50)),
                        ("100", Lit::Int(100)),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "temporaryMembership",
                label: "Temporary Membership",
                description: "Temporary Membership",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "IrcColors",
        name: "IrcColors",
        description: "Makes username colors in chat unique, like in IRC clients",
        origin: Origin::Vencord,
        source: "src/plugins/ircColors/index.ts",
        authors: &["Grzesiek11", "jamesbt365"],
        default_on: false,
        settings: &[
            Setting {
                key: "lightness",
                label: "Lightness",
                description: "Lightness, in %. Change if the colors are too light or too dark",
                kind: Kind::Number {
                    default: 70.,
                    min: 0.,
                    max: 100.,
                    step: 1.,
                },
            },
            Setting {
                key: "saturation",
                label: "Saturation",
                description: "Saturation, in %. Change if the colors are too vibrant or dull",
                kind: Kind::Number {
                    default: 100.,
                    min: 0.,
                    max: 100.,
                    step: 1.,
                },
            },
            Setting {
                key: "seed",
                label: "Seed",
                description: "Changing this will shuffle everyone's username color to a new color",
                kind: Kind::Text {
                    default: "",
                    max_len: 200,
                },
            },
            Setting {
                key: "memberListColors",
                label: "Member List Colors",
                description: "Replace role colors in the member list",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "applyColorOnlyToUsersWithoutColor",
                label: "Apply Color Only To Users Without Color",
                description: "Apply colors only to users who don't have a predefined color",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "applyColorOnlyInDms",
                label: "Apply Color Only In DMs",
                description: "Apply colors only in direct messages; do not apply colors in servers.",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "IRememberYou",
        name: "IRememberYou",
        description: "Locally saves everyone you've been communicating with (including servers), in case of lose",
        origin: Origin::Equicord,
        source: "src/equicordplugins/iRememberYou/index.tsx",
        authors: &["zoodogood", "Key", "_.tt"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "JumpTo",
        name: "JumpTo",
        description: "Adds context menu options to jump to the start or bottom of a channel/DM.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/jumpTo/index.tsx",
        authors: &["Samwich", "thororen"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "JumpToTop",
        name: "JumpToTop",
        description: "Adds a button to jump to the first message in a channel",
        origin: Origin::Vencord,
        source: "src/plugins/jumpToTop/index.tsx",
        authors: &["Kaerion"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "KeepCurrentChannel",
        name: "KeepCurrentChannel",
        description: "Attempt to navigate to the channel you were in before switching accounts or loading Discord.",
        origin: Origin::Vencord,
        source: "src/plugins/keepCurrentChannel/index.ts",
        authors: &["Nuckyz"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "KeyboardNavigation",
        name: "KeyboardNavigation",
        description: "Allows you to navigate the UI with a keyboard.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/keyboardNavigation/index.tsx",
        authors: &["Ethan"],
        default_on: false,
        settings: &[Setting {
            key: "allowMouseControl",
            label: "Allow Mouse Control",
            description: "Allow clicking and scrolling inside the keyboard navigation palette.",
            kind: Kind::Switch { default: true },
        }],
    },
    Def {
        id: "KeyboardSounds",
        name: "KeyboardSounds",
        description: "Adds OperaGX or osu! sound effects when typing on your keyboard.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/keyboardSounds/index.ts",
        authors: &["HypedDomi", "Etorix"],
        default_on: false,
        settings: &[
            Setting {
                key: "volume",
                label: "Volume",
                description: "Volume of the keyboard sounds (0-100).",
                kind: Kind::Number {
                    default: 100.,
                    min: 0.,
                    max: 100.,
                    step: 5.,
                },
            },
            Setting {
                key: "soundPack",
                label: "Sound Pack",
                description: "Sound pack to play while typing.",
                kind: Kind::Select {
                    options: &[("OperaGX", Lit::Str("operagx")), ("osu!", Lit::Str("osu"))],
                    default: 0,
                },
            },
        ],
    },
    Def {
        id: "KeywordNotify",
        name: "KeywordNotify",
        description: "Sends a notification if a given message matches certain keywords or regexes",
        origin: Origin::Equicord,
        source: "src/equicordplugins/keywordNotify/index.tsx",
        authors: &["camila314", "x3rt", "benjas333"],
        default_on: false,
        settings: &[
            Setting {
                key: "ignoreBots",
                label: "Ignore Bots",
                description: "Ignore messages from bots",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "amountToKeep",
                label: "Amount To Keep",
                description: "Amount of messages to keep in the log",
                kind: Kind::Number {
                    default: 50.,
                    min: 0.,
                    max: 1000.,
                    step: 1.,
                },
            },
        ],
    },
    Def {
        id: "LastActive",
        name: "LastActive",
        description: "A plugin to jump to last active message from yourself or another user in a channel/server.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/lastActive/index.tsx",
        authors: &["Crxa"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "LimitlessScreenshare",
        name: "LimitlessScreenshare",
        description: "Adds a slider for screenshare resolution and fps.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/limitlessScreenshare/index.tsx",
        authors: &["KawaiianPizza"],
        default_on: false,
        settings: &[
            Setting {
                key: "maxFPS",
                label: "Max FPS",
                description: "Max FPS for the range slider",
                kind: Kind::Number {
                    default: 120.,
                    min: 1.,
                    max: 240.,
                    step: 1.,
                },
            },
            Setting {
                key: "maxResolution",
                label: "Max Resolution",
                description: "Max Resolution for the range slider",
                kind: Kind::Number {
                    default: 1080.,
                    min: 3.,
                    max: 2160.,
                    step: 1.,
                },
            },
            Setting {
                key: "roundResolution",
                label: "Round Resolution",
                description: "Round resolution to the nearest 10p",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "LoadingQuotes",
        name: "LoadingQuotes",
        description: "Replace Discords loading quotes",
        origin: Origin::Vencord,
        source: "src/plugins/loadingQuotes/index.ts",
        authors: &["V", "KraXen72", "UlyssesZhan"],
        default_on: false,
        settings: &[
            Setting {
                key: "replaceEvents",
                label: "Replace Events",
                description: "Should this plugin also apply during events with special event themed quotes? (e.g. Halloween)",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "enablePluginPresetQuotes",
                label: "Enable Plugin Preset Quotes",
                description: "Enable the quotes preset by this plugin",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "enableDiscordPresetQuotes",
                label: "Enable Discord Preset Quotes",
                description: "Enable Discord's preset quotes (including event quotes, during events)",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "additionalQuotes",
                label: "Additional Quotes",
                description: "Additional custom quotes to possibly appear, separated by the below delimiter",
                kind: Kind::Text {
                    default: "",
                    max_len: 4000,
                },
            },
            Setting {
                key: "additionalQuotesDelimiter",
                label: "Additional Quotes Delimiter",
                description: "Delimiter for additional quotes",
                kind: Kind::Text {
                    default: "|",
                    max_len: 32,
                },
            },
        ],
    },
    Def {
        id: "LoginWithQR",
        name: "LoginWithQR",
        description: "Allows you to login to another device by scanning a login QR code, just like on mobile!",
        origin: Origin::Equicord,
        source: "src/equicordplugins/loginWithQR/index.tsx",
        authors: &["nexpid"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "MarkdownTables",
        name: "MarkdownTables",
        description: "Renders markdown tables in Discord messages cleanly.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/markdownTables/index.tsx",
        authors: &["kiniyaku"],
        default_on: false,
        settings: &[Setting {
            key: "hideToggle",
            label: "Hide Toggle",
            description: "Hide the Table/Raw view toggle button.",
            kind: Kind::Switch { default: true },
        }],
    },
    Def {
        id: "MediaPlaybackSpeed",
        name: "MediaPlaybackSpeed",
        description: "Allows changing the (default) playback speed of media embeds",
        origin: Origin::Equicord,
        source: "src/equicordplugins/mediaPlaybackSpeed/index.tsx",
        authors: &["D3SOX"],
        default_on: false,
        settings: &[
            Setting {
                key: "defaultVoiceMessageSpeed",
                label: "Voice messages",
                description: "Default playback speed for voice messages",
                kind: Kind::Number {
                    default: 1.,
                    min: 0.25,
                    max: 3.5,
                    step: 0.25,
                },
            },
            Setting {
                key: "defaultVideoSpeed",
                label: "Videos",
                description: "Default playback speed for videos",
                kind: Kind::Number {
                    default: 1.,
                    min: 0.25,
                    max: 3.5,
                    step: 0.25,
                },
            },
            Setting {
                key: "defaultAudioSpeed",
                label: "Audios",
                description: "Default playback speed for audio attachments",
                kind: Kind::Number {
                    default: 1.,
                    min: 0.25,
                    max: 3.5,
                    step: 0.25,
                },
            },
        ],
    },
    Def {
        id: "MemberCount",
        name: "MemberCount",
        description: "Shows the number of online members, total members, and users in voice channels on the server - in the member list and tooltip.",
        origin: Origin::Vencord,
        source: "src/plugins/memberCount/index.tsx",
        authors: &["V", "Commandtechno", "Apexo"],
        default_on: false,
        settings: &[
            Setting {
                key: "toolTip",
                label: "In the server tooltip",
                description: "Show member count on the server tooltip.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "memberList",
                label: "In the member list",
                description: "Show member count in the member list.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "voiceActivity",
                label: "Voice activity",
                description: "Show voice activity with member count in the member list.",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "MentionAvatars",
        name: "MentionAvatars",
        description: "Shows user avatars and role icons inside mentions",
        origin: Origin::Vencord,
        source: "src/plugins/mentionAvatars/index.tsx",
        authors: &["V", "SerStars"],
        default_on: false,
        settings: &[Setting {
            key: "showAtSymbol",
            label: "Show @ Symbol",
            description: "Whether the the @ symbol should be displayed on user mentions",
            kind: Kind::Switch { default: true },
        }],
    },
    Def {
        id: "MessageBurst",
        name: "MessageBurst",
        description: "Merges messages sent within a time period with your previous sent message if no one else sends a message before you.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/messageBurst/index.ts",
        authors: &["port22exposed"],
        default_on: false,
        settings: &[
            Setting {
                key: "timePeriod",
                label: "Time Period",
                description: "The duration of bursts (in seconds).",
                kind: Kind::Number {
                    default: 3.,
                    min: 1.,
                    max: 60.,
                    step: 1.,
                },
            },
            Setting {
                key: "shouldMergeWithAttachment",
                label: "Merge With Attachment",
                description: "Should the message be merged if the last message has an attachment?",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "useSpace",
                label: "Use Space",
                description: "Whether to add a space between messages when merging instead of new lines.",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "MessageClickActions",
        name: "MessageClickActions",
        description: "Customize click actions on messages: hold Backspace and click to delete, double-click to edit or reply, and more.",
        origin: Origin::Vencord,
        source: "src/plugins/messageClickActions/index.ts",
        authors: &["V", "Key", "ZcraftElite", "omaw"],
        // Double-click to edit was always on before plugins existed; it stays on until turned off.
        default_on: true,
        settings: &[
            Setting {
                key: "singleClickAction",
                label: "Single click (your messages)",
                description: "Action on single click on your own messages.",
                kind: Kind::Select {
                    options: CLICK_ACTIONS,
                    default: 1,
                },
            },
            Setting {
                key: "singleClickModifier",
                label: "Key for single click (your messages)",
                description: "Key that must be held for the single click action on your messages.",
                kind: Kind::Select {
                    options: SINGLE_CLICK_MODIFIERS,
                    default: 0,
                },
            },
            Setting {
                key: "singleClickOthersAction",
                label: "Single click (others' messages)",
                description: "Action on single click on other people's messages.",
                kind: Kind::Select {
                    options: CLICK_ACTIONS,
                    default: 1,
                },
            },
            Setting {
                key: "singleClickOthersModifier",
                label: "Key for single click (others' messages)",
                description: "Key that must be held for the single click action on other people's messages.",
                kind: Kind::Select {
                    options: SINGLE_CLICK_MODIFIERS,
                    default: 0,
                },
            },
            Setting {
                key: "doubleClickAction",
                label: "Double-click (your messages)",
                description: "Action on double-click on your own messages.",
                kind: Kind::Select {
                    options: DOUBLE_CLICK_OWN_ACTIONS,
                    default: 3,
                },
            },
            Setting {
                key: "doubleClickOthersAction",
                label: "Double-click (others' messages)",
                description: "Action on double-click on other people's messages.",
                kind: Kind::Select {
                    options: DOUBLE_CLICK_OTHERS_ACTIONS,
                    default: 2,
                },
            },
            Setting {
                key: "doubleClickModifier",
                label: "Key for double-click",
                description: "Key that must be held for the double-click action.",
                kind: Kind::Select {
                    options: MODIFIERS,
                    default: 0,
                },
            },
            Setting {
                key: "tripleClickAction",
                label: "Triple-click",
                description: "Action on triple-click (needs \"Delay double-click\" below).",
                kind: Kind::Select {
                    options: CLICK_ACTIONS,
                    default: 8,
                },
            },
            Setting {
                key: "tripleClickModifier",
                label: "Key for triple-click",
                description: "Key that must be held for the triple-click action.",
                kind: Kind::Select {
                    options: MODIFIERS,
                    default: 0,
                },
            },
            Setting {
                key: "reactEmoji",
                label: "Reaction emoji",
                description: "Emoji the React action adds: an emoji, or a custom one as name:id.",
                kind: Kind::Text {
                    default: "\u{1f480}",
                    max_len: 200,
                },
            },
            Setting {
                key: "addAdditionalReacts",
                label: "More reactions",
                description: "Also add the extra reaction emojis below.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "additionalReactEmojis",
                label: "Extra reaction emojis",
                description: "Up to 8 more emojis, separated by commas or new lines.",
                kind: Kind::Text {
                    default: "",
                    max_len: 2000,
                },
            },
            Setting {
                key: "disableInDms",
                label: "Off in direct messages",
                description: "Disable all click actions in direct messages.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "disableInSystemDms",
                label: "Off in system DMs",
                description: "Disable all click actions in direct messages from Discord itself.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "clickTimeout",
                label: "Click timeout (ms)",
                description: "Time that tells double and triple clicks apart from single ones.",
                kind: millis(300.),
            },
            Setting {
                key: "doubleClickHoldThreshold",
                label: "Double-click hold limit (ms)",
                description: "Longest hold of a double-click; holding longer selects text instead.",
                kind: millis(150.),
            },
            Setting {
                key: "deferDoubleClickForTriple",
                label: "Delay double-click",
                description: "Wait to allow triple-click actions (triple-click is off without this).",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "selectionHoldTimeout",
                label: "Selection hold (ms)",
                description: "A press held longer than this selects text and runs no action.",
                kind: millis(300.),
            },
            Setting {
                key: "quoteWithReply",
                label: "Quote replies",
                description: "When quoting, also reply to the message.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "useSelectionForQuote",
                label: "Quote the selection",
                description: "When quoting, use the selected text if there is one.",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "MessageColors",
        name: "MessageColors",
        description: "Displays color codes like #FF0042 inside of messages",
        origin: Origin::Equicord,
        source: "src/equicordplugins/messageColors/index.tsx",
        authors: &["Hen"],
        default_on: false,
        settings: &[
            Setting {
                key: "renderType",
                label: "Render Type",
                description: "How color codes are displayed in messages.",
                kind: Kind::Select {
                    options: &[
                        ("Block nearby", Lit::Int(0)),
                        ("Text color", Lit::Int(1)),
                        ("Background color", Lit::Int(2)),
                    ],
                    default: 1,
                },
            },
            Setting {
                key: "enableShortHexCodes",
                label: "Enable Short Hex Codes",
                description: "Highlight short 3-digit hex codes like #f0a.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "blockView",
                label: "Block Side",
                description: "Which side of the color code shows the swatch block.",
                kind: Kind::Select {
                    options: &[
                        ("Left side", Lit::Int(0)),
                        ("Right side", Lit::Int(1)),
                        ("Both sides", Lit::Int(2)),
                    ],
                    default: 1,
                },
            },
        ],
    },
    Def {
        id: "MessageFetchTimer",
        name: "MessageFetchTimer",
        description: "Shows how long it took to fetch messages for the current channel",
        origin: Origin::Equicord,
        source: "src/equicordplugins/messageFetchTimer/index.tsx",
        authors: &["GroupXyz"],
        default_on: false,
        settings: &[
            Setting {
                key: "showIcon",
                label: "Show Icon",
                description: "Show fetch time icon in message bar",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showMs",
                label: "Show Milliseconds",
                description: "Show milliseconds in timing",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "iconColor",
                label: "Icon Color",
                description: "Icon color (hex or CSS color value)",
                kind: Kind::Text {
                    default: "#00d166",
                    max_len: 32,
                },
            },
        ],
    },
    Def {
        id: "MessageLatency",
        name: "MessageLatency",
        description: "Displays an indicator for messages that took >= N seconds to send.",
        origin: Origin::Vencord,
        source: "src/plugins/messageLatency/index.tsx",
        authors: &["arHSM"],
        default_on: false,
        settings: &[
            Setting {
                key: "latency",
                label: "Latency Threshold",
                description: "Threshold in seconds for the latency indicator.",
                kind: Kind::Number {
                    default: 2.0,
                    min: 0.0,
                    max: 300.0,
                    step: 1.0,
                },
            },
            Setting {
                key: "detectDiscordKotlin",
                label: "Detect Old Android Clients",
                description: "Detect old Discord Android clients.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showMillis",
                label: "Show Milliseconds",
                description: "Include millisecond precision in latency deltas.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "ignoreSelf",
                label: "Ignore Self",
                description: "Do not add latency indicators to your own messages.",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "MessageLinkEmbeds",
        name: "MessageLinkEmbeds",
        description: "Adds a preview to messages that link another message.",
        origin: Origin::Vencord,
        source: "src/plugins/messageLinkEmbeds/index.tsx",
        authors: &["sunnie", "V", "RyanCaoDev"],
        default_on: false,
        settings: &[
            Setting {
                key: "messageBackgroundColor",
                label: "Message Background Color",
                description: "Use the message background color styling on embedded message previews.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "automodEmbeds",
                label: "AutoMod Embeds",
                description: "How message link embeds handle AutoMod messages.",
                kind: Kind::Select {
                    options: &[
                        ("Never replace AutoMod embeds", Lit::Str("never")),
                        ("Always replace AutoMod embeds", Lit::Str("always")),
                        ("Prefer replacing AutoMod embeds", Lit::Str("prefer")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "listMode",
                label: "List Mode",
                description: "Whether ID List acts as a blacklist or whitelist.",
                kind: Kind::Select {
                    options: &[
                        ("Blacklist", Lit::Str("blacklist")),
                        ("Whitelist", Lit::Str("whitelist")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "idList",
                label: "ID List",
                description: "Server, channel, or user IDs to blacklist or whitelist (comma/space separated).",
                kind: Kind::Text {
                    default: "",
                    max_len: 2048,
                },
            },
        ],
    },
    Def {
        id: "MessageLinkTooltip",
        name: "MessageLinkTooltip",
        description: "Like MessageLinkEmbeds, but in a tooltip.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/messageLinkTooltip/index.tsx",
        authors: &["Kyuuhachi"],
        default_on: false,
        settings: &[
            Setting {
                key: "onLink",
                label: "On Links",
                description: "Show tooltip previews when hovering Discord message links.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "onReply",
                label: "On Replies",
                description: "Show tooltip previews when hovering reply headers.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "onForward",
                label: "On Forwards",
                description: "Show tooltip previews when hovering forwarded messages.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "display",
                label: "Display Style",
                description: "Tooltip layout style for message previews.",
                kind: Kind::Select {
                    options: &[
                        ("Auto", Lit::Str("auto")),
                        ("Compact", Lit::Str("compact")),
                        ("Cozy", Lit::Str("cozy")),
                    ],
                    default: 0,
                },
            },
        ],
    },
    Def {
        id: "MessageLogger",
        name: "MessageLogger",
        description: "Temporarily logs deleted and edited messages.",
        origin: Origin::Vencord,
        source: "src/plugins/messageLogger/index.tsx",
        authors: &[
            "rushii",
            "V",
            "AutumnVN",
            "Nickyux",
            "Kyuuhachi",
            "sadan",
            "justjxke",
            "f3tch",
        ],
        default_on: false,
        settings: &[
            Setting {
                key: "deleteStyle",
                label: "Delete Style",
                description: "The style of deleted messages",
                kind: Kind::Select {
                    options: &[
                        ("Red text", Lit::Str("text")),
                        ("Red overlay", Lit::Str("overlay")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "logDeletes",
                label: "Log Deletes",
                description: "Whether to log deleted messages",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "collapseDeleted",
                label: "Collapse Deleted",
                description: "Whether to collapse deleted messages, similar to blocked messages",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "logEdits",
                label: "Log Edits",
                description: "Whether to log edited messages",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "logDeletedAttachments",
                label: "Log Deleted Attachments",
                description: "Whether to log deleted attachments",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "inlineEdits",
                label: "Inline Edits",
                description: "Whether to display edit history as part of message content",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "ignoreBots",
                label: "Ignore Bots",
                description: "Whether to ignore messages by bots",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "ignoreSelf",
                label: "Ignore Self",
                description: "Whether to ignore messages by yourself",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "ignoreSelfEdits",
                label: "Ignore Self Edits",
                description: "Whether to ignore edits by yourself",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "ignoreUsers",
                label: "Ignore Users",
                description: "Comma-separated list of user IDs to ignore",
                kind: Kind::Text {
                    default: "",
                    max_len: 4000,
                },
            },
            Setting {
                key: "ignoreChannels",
                label: "Ignore Channels",
                description: "Comma-separated list of channel IDs to ignore",
                kind: Kind::Text {
                    default: "",
                    max_len: 4000,
                },
            },
            Setting {
                key: "ignoreGuilds",
                label: "Ignore Guilds",
                description: "Comma-separated list of guild IDs to ignore",
                kind: Kind::Text {
                    default: "",
                    max_len: 4000,
                },
            },
            Setting {
                key: "showEditDiffs",
                label: "Show Edit Diffs",
                description: "Show visual differences between edited message versions",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "separatedDiffs",
                label: "Separated Diffs",
                description: "Separate addition and removals in diffs for a more readable differential",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "MessageLoggerEnhanced",
        name: "MessageLoggerEnhanced",
        description: "Improves MessageLogger with edited message history, ghost ping detection and more",
        origin: Origin::Equicord,
        source: "src/equicordplugins/messageLoggerEnhanced/index.tsx",
        authors: &["Syncxv", "Key"],
        default_on: false,
        settings: &[
            Setting {
                key: "saveMessages",
                label: "Save Messages",
                description: "Whether to save the deleted and edited messages.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "saveImages",
                label: "Save Images",
                description: "Save deleted attachments.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "sortNewest",
                label: "Sort Newest",
                description: "Sort logs by newest.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "cacheMessagesFromServers",
                label: "Cache Messages From Servers",
                description: "Usually message logger only logs from whitelisted ids and dms, enabling this would mean it would log messages from all servers as well. Note that this may cause the cache to exceed its limit, resulting in some messages being missed. If you are in a lot of servers, this may significantly increase the chances of messages being logged, which can result in a large message record and the inclusion of irrelevant messages.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "ignoreBots",
                label: "Ignore Bots",
                description: "Whether to ignore messages by bots",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "ignoreWebhooks",
                label: "Ignore Webhooks",
                description: "Whether to ignore messages by webhooks",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "ignoreSelf",
                label: "Ignore Self",
                description: "Whether to ignore messages by yourself",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "ignoreMutedGuilds",
                label: "Ignore Muted Guilds",
                description: "Messages in muted guilds will not be logged. Whitelisted users/channels in muted guilds will still be logged.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "ignoreMutedCategories",
                label: "Ignore Muted Categories",
                description: "Messages in channels belonging to muted categories will not be logged. Whitelisted users/channels in muted guilds will still be logged.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "ignoreMutedChannels",
                label: "Ignore Muted Channels",
                description: "Messages in muted channels will not be logged. Whitelisted users/channels in muted guilds will still be logged.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "alwaysLogDirectMessages",
                label: "Always Log Direct Messages",
                description: "Always log DMs",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "alwaysLogCurrentChannel",
                label: "Always Log Current Channel",
                description: "Always log current selected channel. Blacklisted channels/users will still be ignored.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "permanentlyRemoveLogByDefault",
                label: "Permanently Remove Log By Default",
                description: "Vencord's base MessageLogger remove log button wiil delete logs permanently",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "ShowLogsButton",
                label: "Show Logs Button",
                description: "Toggle to whenever show the toolbox or not",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "ShowWhereMessageIsFrom",
                label: "Show Where Message Is From",
                description: "Show message channel/author name and server name",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "messagesToDisplayAtOnceInLogs",
                label: "Messages To Display At Once In Logs",
                description: "Number of messages to display at once in logs & number of messages to load when loading more messages in logs.",
                kind: Kind::Number {
                    default: 100.,
                    min: 1.,
                    max: 10000.,
                    step: 1.,
                },
            },
            Setting {
                key: "messageLimit",
                label: "Message Limit",
                description: "Maximum number of messages to save. Older messages are deleted when the limit is reached. 0 means there is no limit",
                kind: Kind::Number {
                    default: 200.,
                    min: 0.,
                    max: 100000.,
                    step: 1.,
                },
            },
            Setting {
                key: "attachmentSizeLimitInMegabytes",
                label: "Attachment Size Limit In Megabytes",
                description: "Maximum size of an attachment in megabytes to save. Attachments larger than this size will not be saved.",
                kind: Kind::Number {
                    default: 12.,
                    min: 0.,
                    max: 1000.,
                    step: 1.,
                },
            },
            Setting {
                key: "attachmentFileExtensions",
                label: "Attachment File Extensions",
                description: "Comma separated list of file extensions to save. Attachments with file extensions not in this list will not be saved.",
                kind: Kind::Text {
                    default: "png,jpg,jpeg,gif,webp,mp4,webm,mp3,ogg,wav",
                    max_len: 1000,
                },
            },
            Setting {
                key: "cacheLimit",
                label: "Cache Limit",
                description: "Maximum number of messages to store in the cache. Older messages are deleted when the limit is reached. This helps reduce memory usage and improve performance. 0 means there is no limit",
                kind: Kind::Number {
                    default: 1000.,
                    min: 0.,
                    max: 100000.,
                    step: 1.,
                },
            },
            Setting {
                key: "timeBasedCleanupMinutes",
                label: "Time Based Cleanup Minutes",
                description: "Automatically remove messages from servers that are older than this many minutes. Set to 0 to disable time-based cleanup.",
                kind: Kind::Number {
                    default: 0.,
                    min: 0.,
                    max: 525600.,
                    step: 1.,
                },
            },
            Setting {
                key: "preserveCurrentChannel",
                label: "Preserve Current Channel",
                description: "When enabled, messages in your currently selected channel are not affected by time-based cleanup.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "whitelistedIds",
                label: "Whitelisted Ids",
                description: "Server, channel, or user IDs to always show in message log.",
                kind: Kind::Text {
                    default: "",
                    max_len: 4000,
                },
            },
            Setting {
                key: "blacklistedIds",
                label: "Blacklisted Ids",
                description: "Server, channel, or user IDs to never show in message log.",
                kind: Kind::Text {
                    default: "",
                    max_len: 4000,
                },
            },
            Setting {
                key: "imageCacheDir",
                label: "Image Cache Dir",
                description: "Select saved images directory",
                kind: Kind::Text {
                    default: "",
                    max_len: 1000,
                },
            },
            Setting {
                key: "logsDir",
                label: "Logs Dir",
                description: "Select logs directory",
                kind: Kind::Text {
                    default: "",
                    max_len: 1000,
                },
            },
            Setting {
                key: "clearLogsOnRestart",
                label: "Clear Logs On Restart",
                description: "Clear logs when Discord restarts.",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "MessageNotifier",
        name: "MessageNotifier",
        description: "Get toasts for when chosen users send a message",
        origin: Origin::Equicord,
        source: "src/equicordplugins/messageNotifier/index.ts",
        authors: &["cassie", "mochie"],
        default_on: false,
        settings: &[Setting {
            key: "users",
            label: "Users",
            description: "Comma separated list of user ids to get message toasts for",
            kind: Kind::Text {
                default: "",
                max_len: 4000,
            },
        }],
    },
    Def {
        id: "MessagePeek",
        name: "MessagePeek",
        description: "Shows the last message preview and timestamp in the Direct Messages list.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/messagePeek/index.tsx",
        authors: &["prism", "justjxke"],
        default_on: false,
        settings: &[Setting {
            key: "hideMuted",
            label: "Hide muted",
            description: "Hide message previews and timestamps for muted DMs and group chats.",
            kind: Kind::Switch { default: false },
        }],
    },
    Def {
        id: "MessageTags",
        name: "MessageTags",
        description: "Allows you to create custom slash commands / tags",
        origin: Origin::Vencord,
        source: "src/plugins/customCommands/index.ts",
        authors: &["V", "Luny"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "MessageTranslate",
        name: "MessageTranslate",
        description: "Auto translate messages to your language with caching, per-channel toggles, and more options.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/messageTranslate/index.tsx",
        authors: &["creations"],
        default_on: false,
        settings: &[
            Setting {
                key: "targetLanguage",
                label: "Target Language",
                description: "Target language code for translations (e.g. en, es, fr, de, ja).",
                kind: Kind::Text {
                    default: "en",
                    max_len: 32,
                },
            },
            Setting {
                key: "excludedLanguages",
                label: "Excluded Languages",
                description: "Language codes to exclude from translation (comma-separated).",
                kind: Kind::Text {
                    default: "en",
                    max_len: 500,
                },
            },
            Setting {
                key: "confidenceRequirement",
                label: "Confidence Requirement",
                description: "Minimum confidence (0 to 1) required to show a translation.",
                kind: Kind::Number {
                    default: 0.8,
                    min: 0.,
                    max: 1.,
                    step: 0.1,
                },
            },
            Setting {
                key: "autoTranslate",
                label: "Auto Translate",
                description: "Automatically translate incoming messages as they appear.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "skipOwnMessages",
                label: "Skip Own Messages",
                description: "Do not translate your own messages.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "skipBotMessages",
                label: "Skip Bot Messages",
                description: "Do not translate bot messages.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "ignoredGuilds",
                label: "Ignored Servers",
                description: "Comma-separated list of server IDs to not translate in.",
                kind: Kind::Text {
                    default: "",
                    max_len: 2000,
                },
            },
            Setting {
                key: "ignoredChannels",
                label: "Ignored Channels",
                description: "Comma-separated list of channel IDs to not translate in.",
                kind: Kind::Text {
                    default: "",
                    max_len: 2000,
                },
            },
            Setting {
                key: "ignoredUsers",
                label: "Ignored Users",
                description: "Comma-separated list of user IDs to not translate.",
                kind: Kind::Text {
                    default: "",
                    max_len: 2000,
                },
            },
            Setting {
                key: "showIndicator",
                label: "Show Indicator",
                description: "Append a small (translated) indicator to translated messages.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showOriginal",
                label: "Display Mode",
                description: "Show the original and translated text.",
                kind: Kind::Select {
                    options: &[
                        ("Don't show original", Lit::Str("no-orig")),
                        ("Show original in subtext", Lit::Str("orig-in-subtext")),
                        (
                            "Show original message, translation in subtext",
                            Lit::Str("trans-in-subtext"),
                        ),
                    ],
                    default: 0,
                },
            },
        ],
    },
    Def {
        id: "MicLoopbackTester",
        name: "MicLoopbackTester",
        description: "Adds a mic loopback toggle in the user panel to hear and test your microphone.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/micLoopbackTester/index.tsx",
        authors: &["Equicord"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "MoreCommands",
        name: "MoreCommands",
        description: "Adds various fun and useful commands",
        origin: Origin::Equicord,
        source: "src/equicordplugins/moreCommands/index.ts",
        authors: &[
            "ArjixWasTaken",
            "Amy",
            "Samu",
            "zyqunix",
            "Shady Goat",
            "thororen",
            "Korbo",
            "verticalsync.",
            "Amy",
            "Samwich",
            "Fafa",
            "Jacob.Tm",
            "voidbbg",
        ],
        default_on: false,
        settings: &[
            Setting {
                key: "addFreakyEnding",
                label: "Add Freaky Ending",
                description: "Add 👅 or ❤️ at the end",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "uwuEveryMessage",
                label: "Uwu Every Message",
                description: "Make every single message uwuified",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "uwuEverything",
                label: "Uwu Everything",
                description: "Makes *all* text uwuified - really bad idea",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "MoreStickers",
        name: "MoreStickers",
        description: "Adds sticker packs from other social media platforms (e.g. LINE) to the sticker picker.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/moreStickers.desktop/index.tsx",
        authors: &["Leko", "Arjix"],
        default_on: false,
        settings: &[Setting {
            key: "promptToUpload",
            label: "Prompt to Upload",
            description: "Inserts the picked sticker into your composer instead of sending immediately.",
            kind: Kind::Switch { default: false },
        }],
    },
    Def {
        id: "MoreUserTags",
        name: "MoreUserTags",
        description: "Adds tags for webhooks and moderative roles (owner, admin, etc.)",
        origin: Origin::Equicord,
        source: "src/equicordplugins/moreUserTags/index.tsx",
        authors: &[
            "Cynosphere",
            "sunnie",
            "RyanCaoDev",
            "LordElias",
            "AutumnVN",
            "Hen",
            "meowabyte",
        ],
        default_on: false,
        settings: &[
            Setting {
                key: "dontShowForBots",
                label: "Don't show for bots",
                description: "Don't show extra tags for bots (excluding webhooks)",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "dontShowBotTag",
                label: "Hide APP / BOT tag",
                description: "Only show extra tags for bots / Hide [APP] text",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "showWebhookTagFully",
                label: "Show Webhook tag in followed channels",
                description: "Show Webhook tag in followed channels like announcements",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "noAppsAllowed",
                label: "Replace APP with BOT",
                description: "Replaces app for bot",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "tagSettings",
                label: "Tag settings",
                description: "Text and visibility for each role or webhook tag.",
                kind: Kind::List {
                    fields: MORE_USER_TAG_FIELDS,
                    defaults: MORE_USER_TAG_DEFAULTS,
                    trailing_empty: false,
                    object_key: Some("tag"),
                },
            },
        ],
    },
    Def {
        id: "Moyai",
        name: "Moyai",
        description: "Plays a Moyai sound effect whenever a moyai emoji is sent, reacted, or used as a voice effect.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/moyai/index.ts",
        authors: &["Megumin", "Nuckyz"],
        default_on: false,
        settings: &[
            Setting {
                key: "volume",
                label: "Volume",
                description: "Volume of the Moyai sound.",
                kind: Kind::Number {
                    default: 0.5,
                    min: 0.0,
                    max: 1.0,
                    step: 0.1,
                },
            },
            Setting {
                key: "quality",
                label: "Quality",
                description: "Quality of the Moyai sound.",
                kind: Kind::Select {
                    options: &[("Normal", Lit::Str("Normal")), ("HD", Lit::Str("HD"))],
                    default: 0,
                },
            },
            Setting {
                key: "triggerWhenUnfocused",
                label: "Trigger When Unfocused",
                description: "Trigger even when the window is unfocused.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "ignoreBots",
                label: "Ignore Bots",
                description: "Ignore messages and reactions from bots.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "ignoreBlocked",
                label: "Ignore Blocked",
                description: "Ignore blocked users.",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "MusicControls",
        name: "MusicControls",
        description: "Music Controls and synced lyrics for Spotify and Tidal in the account panel.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/musicControls/index.tsx",
        authors: &[
            "Ven",
            "afn",
            "KraXen72",
            "Av32000",
            "nin0dev",
            "thororen",
            "vmohammad",
            "Joona",
        ],
        default_on: false,
        settings: &[
            Setting {
                key: "hoverControls",
                label: "Hover Controls",
                description: "Show transport controls only while hovering over the player.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "showMusicNoteOnNoLyrics",
                label: "Note Icon on No Lyrics",
                description: "Show a music note icon when no lyrics are found.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "lyricsPosition",
                label: "Lyrics Position",
                description: "Position of the synced lyrics display relative to the player card.",
                kind: Kind::Select {
                    options: &[
                        ("Above Player(s)", Lit::Str("above")),
                        ("Below Player(s)", Lit::Str("below")),
                    ],
                    default: 1,
                },
            },
            Setting {
                key: "translateTo",
                label: "Translate Lyrics To",
                description: "Target language for automatic lyrics translation.",
                kind: Kind::Select {
                    options: MUSIC_CONTROLS_LANGUAGES,
                    default: 0,
                },
            },
            Setting {
                key: "lyricsConversion",
                label: "Lyrics Conversion",
                description: "Automatically translate or romanize fetched lyrics.",
                kind: Kind::Select {
                    options: &[
                        ("None", Lit::Str("None")),
                        ("Translate", Lit::Str("Translated")),
                        ("Romanize", Lit::Str("Romanized")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "showFailedToasts",
                label: "Hide Failed Lyrics Notices",
                description: "Suppress error notices when lyrics fail to fetch.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "lyricDelay",
                label: "Lyric Timing Offset (ms)",
                description: "Shift lyrics synchronization earlier or later (-2500 to 2500 ms).",
                kind: Kind::Number {
                    default: 0.0,
                    min: -2500.0,
                    max: 2500.0,
                    step: 250.0,
                },
            },
            Setting {
                key: "showSpotifyControls",
                label: "Show Spotify Controls",
                description: "Show Spotify player controls above the user panel.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "showSpotifyLyrics",
                label: "Show Spotify Lyrics",
                description: "Show synced lyrics for the active Spotify track.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "useSpotifyUris",
                label: "Use Spotify URIs",
                description: "Open spotify: URIs instead of https://open.spotify.com links.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "previousButtonRestartsTrack",
                label: "Previous Restarts Track",
                description: "Restart the current track when pressing Previous after 3 seconds.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showTidalControls",
                label: "Show Tidal Player",
                description: "Show Tidal player controls over the local WebSocket.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "showTidalLyrics",
                label: "Show Tidal Lyrics",
                description: "Show synced lyrics for the active Tidal track.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "websocketURL",
                label: "Tidal WebSocket URL",
                description: "WebSocket address for TidaLuna (@vmohammad/api), default ws://localhost:24123.",
                kind: Kind::Text {
                    default: "ws://localhost:24123",
                    max_len: 256,
                },
            },
        ],
    },
    Def {
        id: "MusicRichPresence",
        name: "MusicRichPresence",
        description: "Rich presence for Last.fm and ListenBrainz scrobbles.",
        origin: Origin::Vencord,
        source: "src/plugins/musicRichPresence/index.tsx",
        authors: &[
            "rini",
            "V",
            "angelcube",
            "RuiNtD",
            "blahaj.zip",
            "archer_uwu",
        ],
        default_on: false,
        settings: &[
            Setting {
                key: "scrobblerBackend",
                label: "Scrobbler Backend",
                description: "Which music scrobbling service to fetch now-playing tracks from.",
                kind: Kind::Select {
                    options: &[
                        ("Last.fm", Lit::Str("lastfm")),
                        ("ListenBrainz", Lit::Str("listenbrainz")),
                        (
                            "ListenBrainz-compatible",
                            Lit::Str("listenbrainz-compatible"),
                        ),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "instanceBaseURL",
                label: "Instance URL",
                description: "Base web URL for ListenBrainz-compatible instances.",
                kind: Kind::Text {
                    default: "",
                    max_len: 512,
                },
            },
            Setting {
                key: "instanceAPIBaseUrl",
                label: "Instance API URL",
                description: "Base API URL for ListenBrainz-compatible instances.",
                kind: Kind::Text {
                    default: "",
                    max_len: 512,
                },
            },
            Setting {
                key: "apiKey",
                label: "Last.fm API Key",
                description: "Optional custom Last.fm API key (uses shared key if empty).",
                kind: Kind::Text {
                    default: "",
                    max_len: 256,
                },
            },
            Setting {
                key: "username",
                label: "Username",
                description: "Your Last.fm or ListenBrainz username.",
                kind: Kind::Text {
                    default: "",
                    max_len: 128,
                },
            },
            Setting {
                key: "shareUsername",
                label: "Share Profile Link",
                description: "Show a button on your presence linking to your scrobbler profile.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "clickableLinks",
                label: "Clickable Links",
                description: "Make song and artist lines clickable in your rich presence.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "hideWithSpotify",
                label: "Hide with Spotify",
                description: "Hide music presence while Spotify playback is detected.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "hideWithActivity",
                label: "Hide with Other Activity",
                description: "Hide music presence while another game or RPC activity is active.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "statusName",
                label: "Custom Status Name",
                description: "Name shown when Name Format uses your custom status name.",
                kind: Kind::Text {
                    default: "some music",
                    max_len: 128,
                },
            },
            Setting {
                key: "statusDisplayType",
                label: "Status Display",
                description: "What part of the track to show in your main status line.",
                kind: Kind::Select {
                    options: &[
                        ("Artist name", Lit::Str("artist")),
                        ("Off (activity name)", Lit::Str("off")),
                        ("Track title", Lit::Str("track")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "nameFormat",
                label: "Name Format",
                description: "Format for the rich presence title.",
                kind: Kind::Select {
                    options: &[
                        ("Custom status name", Lit::Str("status-name")),
                        ("Service name", Lit::Str("service-name")),
                        ("Artist - Song", Lit::Str("artist-first")),
                        ("Song - Artist", Lit::Str("song-first")),
                        ("Artist only", Lit::Str("artist")),
                        ("Song only", Lit::Str("song")),
                        ("Album only", Lit::Str("album")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "useListeningStatus",
                label: "Use Listening Status",
                description: "Use 'Listening to' instead of 'Playing' activity type.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "missingArt",
                label: "Missing Album Art Fallback",
                description: "What image to show when album cover art is missing.",
                kind: Kind::Select {
                    options: &[
                        ("Service logo", Lit::Str("logo")),
                        ("Placeholder note", Lit::Str("placeholder")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "showLogo",
                label: "Show Scrobbler Logo",
                description: "Show the Last.fm / ListenBrainz small icon badge.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showAlbumCover",
                label: "Show Album Cover",
                description: "Display album cover artwork in the large image slot.",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "MuteChannelMentions",
        name: "MuteChannelMentions",
        description: "Hides mention badges from the channels you pick, both on the channel and on the server icon.                       Nothing is sent to Discord.",
        origin: Origin::Equicord,
        source: "src/userplugins/muteChannelMentions/index.tsx",
        authors: &["ShaggyLorean"],
        default_on: false,
        settings: &[
            Setting {
                key: "channelIds",
                label: "Channel IDs",
                description: "Comma separated channel IDs whose mention badges are hidden.",
                kind: Kind::Text {
                    default: "",
                    max_len: 4000,
                },
            },
            Setting {
                key: "onlyEveryone",
                label: "Only @everyone",
                description: "Only hide @everyone, @here and role pings. Direct mentions of you still show.",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "MutedServersActivityBadge",
        name: "MutedServersActivityBadge",
        description: "Keeps the servers activity badge visible even when server is muted.",
        origin: Origin::Equicord,
        source: "src/plugins/mutedServersActivityBadge/index.ts",
        authors: &["NiNoX"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "MutualGroupDMs",
        name: "MutualGroupDMs",
        description: "Shows mutual group DMs in profiles.",
        origin: Origin::Vencord,
        source: "src/plugins/mutualGroupDMs/index.tsx",
        authors: &["amia"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "NewGuildSettings",
        name: "NewGuildSettings",
        description: "Automatically mute new servers and change various other settings upon joining",
        origin: Origin::Vencord,
        source: "src/plugins/newGuildSettings/index.tsx",
        authors: &["Glitchy", "Nuckyz", "carince", "Mopi", "GabiRP"],
        default_on: false,
        settings: &[
            Setting {
                key: "guild",
                label: "Guild",
                description: "Mute Guild automatically",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "messages",
                label: "Messages",
                description: "Server Notification Settings",
                kind: Kind::Select {
                    options: &[
                        ("All messages", Lit::Int(0)),
                        ("Only @mentions", Lit::Int(1)),
                        ("Nothing", Lit::Int(2)),
                        ("Server default", Lit::Int(3)),
                    ],
                    default: 3,
                },
            },
            Setting {
                key: "everyone",
                label: "Everyone",
                description: "Suppress @everyone and @here",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "role",
                label: "Role",
                description: "Suppress All Role @mentions",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "highlights",
                label: "Highlights",
                description: "Suppress Highlights automatically",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "events",
                label: "Events",
                description: "Mute New Events automatically",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showAllChannels",
                label: "Show All Channels",
                description: "Show all channels automatically",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "mobilePush",
                label: "Mobile Push",
                description: "Mute Mobile Push Notifications automatically",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "voiceChannels",
                label: "Voice Channels",
                description: "Hide names in Voice channels automatically",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "NewPluginsManager",
        name: "NewPluginsManager",
        description: "Highlights and notifies you when new plugins or settings are added.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/newPluginsManager/index.tsx",
        authors: &["Sqaaakoi"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "NoBlockedMessages",
        name: "NoBlockedMessages",
        description: "Hide all blocked/ignored messages from chat completely.",
        origin: Origin::Vencord,
        source: "src/plugins/noBlockedMessages/index.ts",
        authors: &["rushii", "Samu", "jamesbt365", "Elvyra", "Etorix"],
        default_on: false,
        settings: &[
            Setting {
                key: "alsoHideIgnoredUsers",
                label: "Also Hide Ignored Users",
                description: "Also hide messages from ignored users.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "disableNotifications",
                label: "Disable Notifications",
                description: "Hide new message notifications for blocked users. Always true if \"Default Hide Users\" is enabled below and the user triggering the notification is not exempted in \"Override Users\".",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "allowAutoModMessages",
                label: "Allow Auto Mod Messages",
                description: "Allow messages sent by AutoMod to bypass filtering.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "hideBlockedUserReplies",
                label: "Hide Blocked User Replies",
                description: "Hide replies to blocked users.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "defaultHideUsers",
                label: "Default Hide Users",
                description: "If enabled, messages from blocked users will be completely hidden and any messages from user IDs in the override list will be collapsed (default Discord behavior) instead. If disabled, messages from blocked users will be collapsed and any messages from user IDs in the override list will be completely hidden instead.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "overrideUsers",
                label: "Override Users",
                description: "Comma separated list of user IDs which will be hidden or collapsed instead of the default behavior selected above.",
                kind: Kind::Text {
                    default: "",
                    max_len: 10000,
                },
            },
        ],
    },
    Def {
        id: "NoF1",
        name: "NoF1",
        description: "Disables F1 help bind.",
        origin: Origin::Vencord,
        source: "src/plugins/noF1/index.ts",
        authors: &["Cynosphere"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "NoMosaic",
        name: "NoMosaic",
        description: "Removes Discord image mosaic.",
        origin: Origin::Vencord,
        source: "src/plugins/noMosaic/index.ts",
        authors: &["AutumnVN"],
        default_on: false,
        settings: &[Setting {
            key: "inlineVideo",
            label: "Inline Video",
            description: "Play videos inline without opening the media viewer modal.",
            kind: Kind::Switch { default: true },
        }],
    },
    Def {
        id: "NoNitroUpsell",
        name: "NoNitroUpsell",
        description: "Removes all of Discord's nitro upsells by tricking the client into thinking you have nitro.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/noNitroUpsell/index.ts",
        authors: &["thororen"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "NoPendingCount",
        name: "NoPendingCount",
        description: "Removes the ping count of incoming friend requests, message requests, and Nitro offers.",
        origin: Origin::Vencord,
        source: "src/plugins/noPendingCount/index.ts",
        authors: &["amia"],
        default_on: false,
        settings: &[
            Setting {
                key: "hideFriendRequestsCount",
                label: "Hide friend request count",
                description: "No number for incoming friend requests on Home and Friends.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "hideMessageRequestsCount",
                label: "Hide message request count",
                description: "No number on Message Requests; the row stays.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "hidePremiumOffersCount",
                label: "Hide Nitro offers count",
                description: "No number for unseen Nitro trials and discounts.",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "NoProfileThemes",
        name: "NoProfileThemes",
        description: "Completely removes Nitro profile themes from everyone but yourself.",
        origin: Origin::Vencord,
        source: "src/plugins/noProfileThemes/index.ts",
        authors: &["TheKodeToad"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "NoReplyMention",
        name: "NoReplyMention",
        description: "Disables reply pings by default",
        origin: Origin::Vencord,
        source: "src/plugins/noReplyMention/index.tsx",
        authors: &["DustyAngel47", "rae", "pylix", "outfoxxed"],
        default_on: false,
        settings: &[
            Setting {
                key: "userList",
                label: "User List",
                description: "List of user ids to allow or exempt pings for (separated by commas or spaces)",
                kind: Kind::Text {
                    default: "1234567890123445,1234567890123445",
                    max_len: 10000,
                },
            },
            Setting {
                key: "roleList",
                label: "Role List",
                description: "List of role ids to allow or exempt pings for (separated by commas or spaces)",
                kind: Kind::Text {
                    default: "1234567890123445,1234567890123445",
                    max_len: 10000,
                },
            },
            Setting {
                key: "shouldPingListed",
                label: "Should Ping Listed",
                description: "Behaviour",
                kind: Kind::Select {
                    options: &[
                        ("Do not ping the listed users / roles", Lit::Bool(false)),
                        ("Only ping the listed users / roles", Lit::Bool(true)),
                    ],
                    default: 1,
                },
            },
            Setting {
                key: "inverseShiftReply",
                label: "Inverse Shift Reply",
                description: "Invert Discord's shift replying behaviour (enable to make shift reply mention user)",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "NoRoleHeaders",
        name: "NoRoleHeaders",
        description: "Removes the role headers in the member list.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/noRoleHeaders/index.ts",
        authors: &["Samwich"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "NoRPC",
        name: "NoRPC",
        description: "Disables Discord's RPC server.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/noRPC.discordDesktop/index.ts",
        authors: &["Cynosphere"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "NoServerEmojis",
        name: "NoServerEmojis",
        description: "Do not show server emojis in the autocomplete menu.",
        origin: Origin::Vencord,
        source: "src/plugins/noServerEmojis/index.ts",
        authors: &["UlyssesZhan"],
        default_on: false,
        settings: &[Setting {
            key: "shownEmojis",
            label: "Shown Emojis",
            description: "The types of emojis to show in the autocomplete menu.",
            kind: Kind::Select {
                options: &[
                    ("Only unicode emojis", Lit::Str("onlyUnicode")),
                    (
                        "Unicode emojis and server emojis from current server",
                        Lit::Str("currentServer"),
                    ),
                    (
                        "Unicode emojis and all server emojis (Discord default)",
                        Lit::Str("all"),
                    ),
                ],
                default: 0,
            },
        }],
    },
    Def {
        id: "NoSystemBadge",
        name: "NoSystemBadge",
        description: "Disables the taskbar and system tray unread count badge.",
        origin: Origin::Vencord,
        source: "src/plugins/noSystemBadge.discordDesktop/index.ts",
        authors: &["rushii"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "NotificationTitle",
        name: "NotificationTitle",
        description: "Makes desktop notifications more informative",
        origin: Origin::Equicord,
        source: "src/equicordplugins/notificationTitle.discordDesktop/index.tsx",
        authors: &["Kyuuhachi"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "NotificationVolume",
        name: "NotificationVolume",
        description: "Save your ears and set a separate volume for notifications and in-app sounds",
        origin: Origin::Vencord,
        source: "src/plugins/notificationVolume/index.ts",
        authors: &["philipbry"],
        default_on: false,
        settings: &[Setting {
            key: "notificationVolume",
            label: "Notification volume",
            description: "Volume multiplier (0 to 100%) for notification and in-app sounds",
            kind: Kind::Number {
                default: 100.,
                min: 0.,
                max: 100.,
                step: 1.,
            },
        }],
    },
    Def {
        id: "NoTypingAnimation",
        name: "NoTypingAnimation",
        description: "Shows the typing dots still instead of pulsing.",
        origin: Origin::Vencord,
        source: "src/plugins/noTypingAnimation/index.ts",
        authors: &["AutumnVN"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "OnePingPerDM",
        name: "OnePingPerDM",
        description: "If unread messages are sent by a user in DMs multiple times, you'll only receive one audio ping. Read the messages to reset the limit.",
        origin: Origin::Vencord,
        source: "src/plugins/onePingPerDM/index.ts",
        authors: &["ProffDea"],
        default_on: false,
        settings: &[
            Setting {
                key: "channelToAffect",
                label: "DMs affected",
                description: "Select the type of DM for the plugin to affect.",
                kind: Kind::Select {
                    options: &[
                        ("Both", Lit::Str("both_dms")),
                        ("User DMs", Lit::Str("user_dm")),
                        ("Group DMs", Lit::Str("group_dm")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "allowMentions",
                label: "Ping for mentions",
                description: "Receive audio pings for @mentions.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "allowEveryone",
                label: "Ping for everyone",
                description: "Receive audio pings for @everyone and @here in group DMs.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "ignoreUsers",
                label: "Never throttled",
                description: "User IDs (comma + space) whose pings should never be throttled.",
                kind: Kind::Text {
                    default: "",
                    max_len: 4000,
                },
            },
            Setting {
                key: "alwaysPlaySound",
                label: "Always play the sound",
                description: "Play the message notification sound even when it is disabled.",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "OpenInApp",
        name: "OpenInApp",
        description: "Open links in their respective apps instead of your browser",
        origin: Origin::Vencord,
        source: "src/plugins/openInApp/index.ts",
        authors: &["V", "Chloe"],
        default_on: false,
        settings: &[
            Setting {
                key: "spotify",
                label: "Spotify",
                description: "Open Spotify links in the Spotify app",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "steam",
                label: "Steam",
                description: "Open Steam links in the Steam app",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "epic",
                label: "Epic",
                description: "Open Epic Games links in the Epic Games Launcher",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "tidal",
                label: "Tidal",
                description: "Open Tidal links in the Tidal app",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "itunes",
                label: "iTunes",
                description: "Open Apple Music links in the iTunes app",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "vrcx",
                label: "Vrcx",
                description: "Open VRChat links in the VRCX app",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "telegram",
                label: "Telegram",
                description: "Open Telegram links in the Telegram app",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "OverrideForumDefaults",
        name: "OverrideForumDefaults",
        description: "Allows you to override default forum layout and sort order.",
        origin: Origin::Vencord,
        source: "src/plugins/overrideForumDefaults/index.tsx",
        authors: &["Inbestigator"],
        default_on: false,
        settings: &[
            Setting {
                key: "defaultLayout",
                label: "Default Layout",
                description: "Which forum layout to use as default.",
                kind: Kind::Select {
                    options: &[("List", Lit::Int(1)), ("Gallery", Lit::Int(2))],
                    default: 0,
                },
            },
            Setting {
                key: "defaultSortOrder",
                label: "Default Sort Order",
                description: "Which forum sort order to use as default.",
                kind: Kind::Select {
                    options: &[
                        ("Recently Active", Lit::Int(0)),
                        ("Date Posted", Lit::Int(1)),
                    ],
                    default: 0,
                },
            },
        ],
    },
    Def {
        id: "PartyMode",
        name: "PartyMode",
        description: "Combo shakes and confetti bursts while typing messages in chat.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/partyMode/index.ts",
        authors: &["UwU"],
        default_on: false,
        settings: &[Setting {
            key: "superIntensePartyMode",
            label: "Party Intensity",
            description: "Controls screen shake intensity and confetti burst size.",
            kind: Kind::Select {
                options: &[
                    ("Normal", Lit::Int(0)),
                    ("Better", Lit::Int(1)),
                    ("Project X", Lit::Int(2)),
                ],
                default: 0,
            },
        }],
    },
    Def {
        id: "PauseInvitesForever",
        name: "PauseInvitesForever",
        description: "Brings back the option to pause invites indefinitely that stupit Discord removed.",
        origin: Origin::Vencord,
        source: "src/plugins/pauseInvitesForever/index.tsx",
        authors: &["Dolfies", "amia"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "PermissionsViewer",
        name: "PermissionsViewer",
        description: "View the permissions a user or channel has, and the roles of a server",
        origin: Origin::Vencord,
        source: "src/plugins/permissionsViewer/index.tsx",
        authors: &["Nuckyz", "V"],
        default_on: false,
        settings: &[Setting {
            key: "permissionsSortOrder",
            label: "Permissions Sort Order",
            description: "The sort method used for defining which role grants an user a certain permission",
            kind: Kind::Select {
                options: &[("Highest Role", Lit::Int(0)), ("Lowest Role", Lit::Int(1))],
                default: 0,
            },
        }],
    },
    Def {
        id: "PetPet",
        name: "PetPet",
        description: "Adds a /petpet slash command to create headpat gifs from any image.",
        origin: Origin::Vencord,
        source: "src/plugins/petpet/index.ts",
        authors: &["V", "u32"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "PictureInPicture",
        name: "PictureInPicture",
        description: "Adds picture in picture to videos (next to the Download button)",
        origin: Origin::Vencord,
        source: "src/plugins/pictureInPicture/index.tsx",
        authors: &["Lumap"],
        default_on: false,
        settings: &[Setting {
            key: "loop",
            label: "Loop",
            description: "Whether to make the PiP video loop or not",
            kind: Kind::Switch { default: true },
        }],
    },
    Def {
        id: "PinDMs",
        name: "PinDMs",
        description: "Allows you to pin private channels to the top of your DM list. To pin/unpin or re-order pins, right click DMs",
        origin: Origin::Vencord,
        source: "src/plugins/pinDms/index.tsx",
        authors: &["V", "Syncxv"],
        default_on: false,
        settings: &[
            Setting {
                key: "pinOrder",
                label: "Pin Order",
                description: "Which order should pinned DMs be displayed in?",
                kind: Kind::Select {
                    options: &[
                        ("Most recent message", Lit::Int(0)),
                        ("Custom (right click channels to reorder)", Lit::Int(1)),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "canCollapseDmSection",
                label: "Can Collapse DM Section",
                description: "Allow uncategorised DMs section to be collapsable",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "dmSectionCollapsed",
                label: "DM Section Collapsed",
                description: "Collapse DM section",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "friendsSidebarGroupDms",
                label: "Friends Sidebar Group Dms",
                description: "Show pinned group DMs in the friends sidebar.",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "PingNotifications",
        name: "PingNotifications",
        description: "Customizable notifications with improved mention formatting",
        origin: Origin::Equicord,
        source: "src/equicordplugins/pingNotifications/index.tsx",
        authors: &["smuki"],
        default_on: false,
        settings: &[
            Setting {
                key: "friends",
                label: "Friends",
                description: "Notify when friends send messages in servers",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "mentions",
                label: "Mentions",
                description: "Notify when someone @mentions you directly",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "dms",
                label: "Direct Messages",
                description: "Notify for direct messages (DMs)",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showInActive",
                label: "Show In Active Channel",
                description: "Show notifications even for currently active channel",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "ignoreMuted",
                label: "Ignore Muted",
                description: "Skip notifications from muted servers, channels, or users",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "PinIcon",
        name: "PinIcon",
        description: "Adds a pin icon to pinned messages",
        origin: Origin::Equicord,
        source: "src/equicordplugins/pinIcon/index.tsx",
        authors: &["i am me"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "PlainFolderIcon",
        name: "PlainFolderIcon",
        description: "Do not show the small server icons in closed folders.",
        origin: Origin::Vencord,
        source: "src/plugins/plainFolderIcon/index.ts",
        authors: &["botato"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "PlatformIndicators",
        name: "PlatformIndicators",
        description: "Adds platform indicators (Desktop, Mobile, Web...) to users.",
        origin: Origin::Equicord,
        source: "src/plugins/platformIndicators/index.tsx",
        authors: &["kemo", "sunnie", "Nuckyz", "V", "neoarz"],
        default_on: false,
        settings: &[
            Setting {
                key: "list",
                label: "Member list",
                description: "Show indicators in the member list.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "profiles",
                label: "Profiles",
                description: "Show indicators in user profiles.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "messages",
                label: "Messages",
                description: "Show indicators inside messages.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "colorMobileIndicator",
                label: "Coloured mobile indicator",
                description: "Whether to make the mobile indicator match the color of the user status.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showBots",
                label: "Bots",
                description: "Whether to show platform indicators on bots.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "ConsoleIcon",
                label: "Console icon",
                description: "What console icon to use.",
                kind: Kind::Select {
                    options: &[
                        ("Equicord", Lit::Str("equicord")),
                        ("Suncord", Lit::Str("suncord")),
                        ("Vencord", Lit::Str("vencord")),
                    ],
                    default: 0,
                },
            },
        ],
    },
    Def {
        id: "PolishWording",
        name: "PolishWording",
        description: "Tweaks your messages to look nicer and have better grammar.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/polishWording/index.ts",
        authors: &["Samwich", "WKoA"],
        default_on: false,
        settings: &[
            Setting {
                key: "quickDisable",
                label: "Quick Disable",
                description: "Prefix a message with \\ to skip polishing on that send.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "blockedWords",
                label: "Blocked Words",
                description: "Comma-separated words to leave untouched.",
                kind: Kind::Text {
                    default: "",
                    max_len: 512,
                },
            },
            Setting {
                key: "fixApostrophes",
                label: "Fix Apostrophes",
                description: "Fix missing apostrophes in common contractions.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "expandContractions",
                label: "Expand Contractions",
                description: "Expand contractions into full words.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "fixCapitalization",
                label: "Fix Capitalization",
                description: "Capitalize the start of sentences and standalone 'I'.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "fixPunctuation",
                label: "Fix Punctuation",
                description: "Append a period when a message has no ending punctuation.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "fixPunctuationFrequency",
                label: "Fix Punctuation Frequency",
                description: "Percentage of eligible messages that receive ending punctuation.",
                kind: Kind::Number {
                    default: 100.,
                    min: 0.,
                    max: 100.,
                    step: 5.,
                },
            },
        ],
    },
    Def {
        id: "PreviewMessage",
        name: "PreviewMessage",
        description: "Lets you preview your message before sending it.",
        origin: Origin::Vencord,
        source: "src/plugins/previewMessage/index.tsx",
        authors: &["Syncxv"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "ProfileSets",
        name: "ProfileSets",
        description: "Save and load local profile presets inside the profile editor.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/profileSets/index.tsx",
        authors: &["omaw", "justjxke"],
        default_on: false,
        settings: &[Setting {
            key: "avatarSize",
            label: "Avatar Preview Size",
            description: "Avatar preview size in the preset list (px).",
            kind: Kind::Number {
                default: 56.,
                min: 40.,
                max: 96.,
                step: 8.,
            },
        }],
    },
    Def {
        id: "Questify",
        name: "Questify",
        description: "Enhance specific Quest features, disable annoyances, or completely remove Quests.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/questify/index.tsx",
        authors: &["Etorix"],
        default_on: false,
        settings: &[
            Setting {
                key: "disableQuestsEverything",
                label: "Completely disable Quest functionality",
                description: "Disable all Quest features, hide Quests across the client, and stop fetching Quest data.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "disableRelocationNotices",
                label: "Disable Discovery relocation notices",
                description: "Hide the Quests tab in the Discovery sidebar.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "disableSponsoredBanner",
                label: "Disable sponsored banner",
                description: "Hide the sponsored hero banner at the top of the Quests page.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "disableAccountPanelPromo",
                label: "Disable account panel promo",
                description: "Hide promoted unenrolled Quest popups above your account panel.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "disableAccountPanelQuestProgress",
                label: "Disable account panel progress",
                description: "Hide active and completed Quest progress above your account panel.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "disableOrbsAndQuestsBadges",
                label: "Disable Quest and Orbs badges",
                description: "Hide the Quest completed and Orbs badges on user profiles.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "disableFriendsListPromo",
                label: "Disable Friends list promo",
                description: "Hide Quest promotions in the Friends list Active Now column.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "disableMembersListPromo",
                label: "Disable Members list promo",
                description: "Hide Quest icons on items in the server Members list.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "preventVideoQuestsPausing",
                label: "Prevent video quests pausing",
                description: "Keep the video quest player from pausing when the window loses focus.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "questButtonDisplay",
                label: "Quest button visibility",
                description: "When to display the Quest button above the server list.",
                kind: Kind::Select {
                    options: QUESTIFY_BUTTON_DISPLAY_OPTIONS,
                    default: 0,
                },
            },
            Setting {
                key: "questButtonIncludedTypes",
                label: "Quest button included types",
                description: "Which reward types and Quest task types count toward the Quest button badge and new-Quest alerts.",
                kind: Kind::List {
                    fields: QUESTIFY_INCLUDED_TYPE_FIELDS,
                    defaults: QUESTIFY_INCLUDED_TYPE_DEFAULTS,
                    trailing_empty: false,
                    object_key: Some("type"),
                },
            },
            Setting {
                key: "questButtonIndicator",
                label: "Quest button unclaimed indicator",
                description: "Whether to show a pill, numeric badge, both, or neither on the Quest button.",
                kind: Kind::Select {
                    options: QUESTIFY_BUTTON_INDICATOR_OPTIONS,
                    default: 2,
                },
            },
            Setting {
                key: "questButtonBadgeColor",
                label: "Quest button badge color",
                description: "Decimal RGB color for the Quest button unclaimed badge (0 to 16777215).",
                kind: Kind::Number {
                    default: 2_842_239.,
                    min: 0.,
                    max: 16_777_215.,
                    step: 1.,
                },
            },
            Setting {
                key: "questButtonLeftClickAction",
                label: "Quest button left-click action",
                description: "Action when left-clicking the Quest button in the server list.",
                kind: Kind::Select {
                    options: QUESTIFY_BUTTON_ACTION_OPTIONS,
                    default: 0,
                },
            },
            Setting {
                key: "questButtonMiddleClickAction",
                label: "Quest button middle-click action",
                description: "Action when middle-clicking the Quest button in the server list.",
                kind: Kind::Select {
                    options: QUESTIFY_BUTTON_ACTION_OPTIONS,
                    default: 2,
                },
            },
            Setting {
                key: "questButtonRightClickAction",
                label: "Quest button right-click action",
                description: "Action when right-clicking the Quest button in the server list.",
                kind: Kind::Select {
                    options: QUESTIFY_BUTTON_ACTION_OPTIONS,
                    default: 1,
                },
            },
            Setting {
                key: "notifyOnQuestComplete",
                label: "Notify on Quest complete",
                description: "Show a notification when a Quest is completed.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "questCompletedAlertSound",
                label: "Quest completed alert sound",
                description: "Sound name to play when a Quest completes (leave empty to disable).",
                kind: Kind::Text {
                    default: "bop_message1",
                    max_len: 64,
                },
            },
            Setting {
                key: "questCompletedAlertVolume",
                label: "Quest completed alert volume",
                description: "Volume (0-100) for the Quest completed alert sound.",
                kind: Kind::Number {
                    default: 100.,
                    min: 0.,
                    max: 100.,
                    step: 1.,
                },
            },
            Setting {
                key: "notifyOnNewQuests",
                label: "Notify on new Quests",
                description: "Show a notification when new eligible Quests are detected.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "newQuestAlertSound",
                label: "New Quest alert sound",
                description: "Sound name to play when new Quests are detected (leave empty to disable).",
                kind: Kind::Text {
                    default: "discodo",
                    max_len: 64,
                },
            },
            Setting {
                key: "newQuestAlertVolume",
                label: "New Quest alert volume",
                description: "Volume (0-100) for the new Quest alert sound.",
                kind: Kind::Number {
                    default: 100.,
                    min: 0.,
                    max: 100.,
                    step: 1.,
                },
            },
            Setting {
                key: "notifyOnNewExcludedQuests",
                label: "Notify on new excluded Quests",
                description: "Show a notification when new excluded Quests appear.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "newExcludedQuestAlertSound",
                label: "New excluded Quest alert sound",
                description: "Sound name to play when new excluded Quests are detected (leave empty to disable).",
                kind: Kind::Text {
                    default: "",
                    max_len: 64,
                },
            },
            Setting {
                key: "newExcludedQuestAlertVolume",
                label: "New excluded Quest alert volume",
                description: "Volume (0-100) for the new excluded Quest alert sound.",
                kind: Kind::Number {
                    default: 100.,
                    min: 0.,
                    max: 100.,
                    step: 1.,
                },
            },
            Setting {
                key: "questFetchInterval",
                label: "Quest auto-fetch interval",
                description: "How often to poll Discord for new Quests in the background.",
                kind: Kind::Select {
                    options: QUESTIFY_FETCH_INTERVAL_OPTIONS,
                    default: 2,
                },
            },
            Setting {
                key: "questTileUnclaimedColor",
                label: "Unclaimed tile tint color",
                description: "Hex (#RRGGBB) or decimal color for unclaimed Quest tiles (empty disables tinting).",
                kind: Kind::Text {
                    default: "#2B5E7F",
                    max_len: 16,
                },
            },
            Setting {
                key: "questTileClaimedColor",
                label: "Claimed tile tint color",
                description: "Hex (#RRGGBB) or decimal color for claimed Quest tiles (empty disables tinting).",
                kind: Kind::Text {
                    default: "#5D2B7F",
                    max_len: 16,
                },
            },
            Setting {
                key: "questTileIgnoredColor",
                label: "Ignored tile tint color",
                description: "Hex (#RRGGBB) or decimal color for ignored Quest tiles (empty disables tinting).",
                kind: Kind::Text {
                    default: "#7F2B2C",
                    max_len: 16,
                },
            },
            Setting {
                key: "questTileExpiredColor",
                label: "Expired tile tint color",
                description: "Hex (#RRGGBB) or decimal color for expired Quest tiles (empty disables tinting).",
                kind: Kind::Text {
                    default: "#242429",
                    max_len: 16,
                },
            },
            Setting {
                key: "questTileGradient",
                label: "Quest tile gradient style",
                description: "Style of the overlay gradient applied to restyled Quest tiles.",
                kind: Kind::Select {
                    options: QUESTIFY_GRADIENT_OPTIONS,
                    default: 0,
                },
            },
            Setting {
                key: "questTilePreload",
                label: "Preload Quest tile assets",
                description: "Load all Quest banner and reward images when the Quests page opens.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "questOrder",
                label: "Quest status sort order",
                description: "Comma-separated status group order for Questify sort (UNCLAIMED, CLAIMED, IGNORED, EXPIRED).",
                kind: Kind::Text {
                    default: "UNCLAIMED,CLAIMED,IGNORED,EXPIRED",
                    max_len: 64,
                },
            },
            Setting {
                key: "hiddenQuestStatuses",
                label: "Hidden Quest statuses",
                description: "Comma-separated Quest statuses to hide from the Quests page.",
                kind: Kind::Text {
                    default: "",
                    max_len: 64,
                },
            },
            Setting {
                key: "unclaimedSubsort",
                label: "Unclaimed Quest subsort",
                description: "Sort order inside the unclaimed Quest group.",
                kind: Kind::Select {
                    options: QUESTIFY_UNCLAIMED_SUBSORT_OPTIONS,
                    default: 2,
                },
            },
            Setting {
                key: "claimedSubsort",
                label: "Claimed Quest subsort",
                description: "Sort order inside the claimed Quest group and Claimed Quests tab.",
                kind: Kind::Select {
                    options: QUESTIFY_CLAIMED_SUBSORT_OPTIONS,
                    default: 2,
                },
            },
            Setting {
                key: "ignoredSubsort",
                label: "Ignored Quest subsort",
                description: "Sort order inside the ignored Quest group.",
                kind: Kind::Select {
                    options: QUESTIFY_UNCLAIMED_SUBSORT_OPTIONS,
                    default: 0,
                },
            },
            Setting {
                key: "expiredSubsort",
                label: "Expired Quest subsort",
                description: "Sort order inside the expired Quest group.",
                kind: Kind::Select {
                    options: QUESTIFY_EXPIRED_SUBSORT_OPTIONS,
                    default: 2,
                },
            },
            Setting {
                key: "rememberQuestPageSort",
                label: "Remember Quest page sort",
                description: "Remember the last selected sort method on the Quests page.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "rememberQuestPageFilters",
                label: "Remember Quest page filters",
                description: "Remember the last selected filters on the Quests page.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "allowChangingDangerousSettings",
                label: "Allow auto-complete and automation settings",
                description: "Unlock Quest auto-complete, mobile video compatibility, and automatic enrollment controls. Off by default.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "autoCompleteQuestTypes",
                label: "Auto-complete Quest types",
                description: "Which Quest task types can be auto-completed in the background (all off by default).",
                kind: Kind::List {
                    fields: QUESTIFY_AUTOCOMPLETE_TYPE_FIELDS,
                    defaults: QUESTIFY_AUTOCOMPLETE_TYPE_DEFAULTS,
                    trailing_empty: false,
                    object_key: Some("type"),
                },
            },
            Setting {
                key: "autoEnrollQuests",
                label: "Auto-enroll eligible Quests",
                description: "Automatically enroll in eligible unclaimed Quests after successful fetches.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "autoCompleteQuests",
                label: "Auto-complete eligible Quests",
                description: "Automatically enroll in and auto-complete eligible Quests with enabled task types after successful fetches.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "autoCompleteQuestsSimultaneously",
                label: "Complete Quests simultaneously",
                description: "Run all queued Quest auto-completes concurrently instead of one at a time.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "resumeInterruptedQuests",
                label: "Resume interrupted Quests",
                description: "Resume auto-completing Quests that were running or queued before a restart (expires after 1 hour).",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "makeMobileVideoQuestsDesktopCompatible",
                label: "Make mobile video Quests desktop compatible",
                description: "Allow mobile-only Video Quests to be watched or auto-completed on desktop.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "completeVideoQuestsQuicker",
                label: "Complete video Quests quicker",
                description: "Use Discord's 24-second progress leeway and elapsed enrollment time during Video Quest auto-completion.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "hideNonAutoCompletableQuests",
                label: "Hide non-auto-completable Quests",
                description: "Hide incomplete Quests that do not have an enabled auto-complete task type.",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "QuickMention",
        name: "QuickMention",
        description: "Adds a quick mention button to the message actions bar.",
        origin: Origin::Vencord,
        source: "src/plugins/quickMention/index.tsx",
        authors: &["kemo"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "QuickReply",
        name: "QuickReply",
        description: "Reply to (ctrl + up/down) and edit (ctrl + shift + up/down) messages via keybinds",
        origin: Origin::Vencord,
        source: "src/plugins/quickReply/index.ts",
        authors: &["fawn", "V", "pylix"],
        default_on: false,
        settings: &[
            Setting {
                key: "shouldMention",
                label: "Should Mention",
                description: "Ping reply by default",
                kind: Kind::Select {
                    options: &[
                        ("Follow NoReplyMention plugin (if enabled)", Lit::Int(2)),
                        ("Enabled", Lit::Int(1)),
                        ("Disabled", Lit::Int(0)),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "ignoreBlockedAndIgnored",
                label: "Ignore Blocked And Ignored",
                description: "Ignore messages by blocked/ignored users when navigating",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "QuickThemeSwitcher",
        name: "QuickThemeSwitcher",
        description: "Quickly switch between built-in and local custom themes using keyboard shortcuts.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/quickThemeSwitcher.discordDesktop/index.tsx",
        authors: &["prism"],
        default_on: false,
        settings: &[
            Setting {
                key: "includeLocal",
                label: "Include Local Themes",
                description: "Include saved custom and local theme presets.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "includeOnline",
                label: "Include Preset Themes",
                description: "Include built-in color preset themes.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "sortOrder",
                label: "Sort Order",
                description: "Sort order for theme cycling.",
                kind: Kind::Select {
                    options: &[
                        ("A-Z", Lit::Str("alphabetical")),
                        ("Z-A", Lit::Str("reverse")),
                        ("Recent", Lit::Str("recent")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "autoRefresh",
                label: "Auto Refresh",
                description: "Refresh the theme list automatically when cycling.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showNotifications",
                label: "Show Notifications",
                description: "Show toast notifications when switching or reloading themes.",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "Quoter",
        name: "Quoter",
        description: "Adds the ability to create an inspirational quote image from a message.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/quoter/index.tsx",
        authors: &["Samwich", "thororen", "neoarz", "prism"],
        default_on: false,
        settings: &[
            Setting {
                key: "watermark",
                label: "Watermark",
                description: "Custom watermark text (max 32 characters)",
                kind: Kind::Text {
                    default: "Made with CloudCord",
                    max_len: 32,
                },
            },
            Setting {
                key: "grayscale",
                label: "Grayscale",
                description: "Enable grayscale by default",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showWatermark",
                label: "Show Watermark",
                description: "Show watermark by default",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "saveAsGif",
                label: "Save as GIF",
                description: "Save as GIF by default",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "RandomVoice",
        name: "RandomVoice",
        description: "Adds a button and keybind to join a random voice channel matching your filters.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/randomVoice/index.tsx",
        authors: &["xijexo", "omaw", "thororen"],
        default_on: false,
        settings: &[
            Setting {
                key: "keybind",
                label: "Keybind",
                description: "Shortcut to join a random voice channel (e.g. Ctrl+Shift+R).",
                kind: Kind::Text {
                    default: "Ctrl+Shift+R",
                    max_len: 64,
                },
            },
            Setting {
                key: "keybindEnabled",
                label: "Enable Keybind",
                description: "Allow the RandomVoice keybind to trigger a join.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "UserAmountOperation",
                label: "User Amount Condition",
                description: "Select comparison for connected user count.",
                kind: Kind::Select {
                    options: RANDOM_VOICE_OPS,
                    default: 0,
                },
            },
            Setting {
                key: "UserAmount",
                label: "User Amount",
                description: "Target user count threshold.",
                kind: Kind::Number {
                    default: 3.,
                    min: 0.,
                    max: 25.,
                    step: 1.,
                },
            },
            Setting {
                key: "spacesLeftOperation",
                label: "Spaces Left Condition",
                description: "Select comparison for remaining open slots.",
                kind: Kind::Select {
                    options: RANDOM_VOICE_OPS,
                    default: 0,
                },
            },
            Setting {
                key: "spacesLeft",
                label: "Spaces Left",
                description: "Target open slot threshold.",
                kind: Kind::Number {
                    default: 3.,
                    min: 0.,
                    max: 25.,
                    step: 1.,
                },
            },
            Setting {
                key: "vcLimitOperation",
                label: "Channel Limit Condition",
                description: "Select comparison for channel user limit.",
                kind: Kind::Select {
                    options: RANDOM_VOICE_OPS,
                    default: 0,
                },
            },
            Setting {
                key: "vcLimit",
                label: "Channel User Limit",
                description: "Target channel user limit threshold.",
                kind: Kind::Number {
                    default: 5.,
                    min: 1.,
                    max: 99.,
                    step: 1.,
                },
            },
            Setting {
                key: "Servers",
                label: "Included Servers",
                description: "Slash or comma-separated server IDs (blank = all joined servers).",
                kind: Kind::Text {
                    default: "",
                    max_len: 2000,
                },
            },
            Setting {
                key: "autoNavigate",
                label: "Auto Navigate",
                description: "Select the server and channel after joining.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "autoCamera",
                label: "Auto Camera",
                description: "Turn on camera after joining.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "autoStream",
                label: "Auto Stream",
                description: "Mark stream enabled preference when joining.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "selfMute",
                label: "Auto Mute",
                description: "Self-mute microphone when joining a random voice channel.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "selfDeafen",
                label: "Auto Deafen",
                description: "Self-deafen when joining a random voice channel.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "leaveEmpty",
                label: "Leave When Empty",
                description: "Automatically jump to another random call when the current voice channel empties.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "prioritizeFriends",
                label: "Prioritize Friends",
                description: "Prefer voice channels with your friends when available.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "avoidStages",
                label: "Avoid Stages",
                description: "Exclude Stage channels.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "avoidAfk",
                label: "Avoid AFK",
                description: "Exclude server AFK channels.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "video",
                label: "Filter: Video On",
                description: "Filter by channels containing members with video enabled.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "stream",
                label: "Filter: Streaming",
                description: "Filter by channels containing live streams.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "mute",
                label: "Filter: Muted",
                description: "Filter by channels containing muted users.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "deafen",
                label: "Filter: Deafened",
                description: "Filter by channels containing deafened users.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "includeStates",
                label: "Include Matching States",
                description: "Require channels to have members matching the enabled state filters above.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "avoidStates",
                label: "Avoid Matching States",
                description: "Exclude channels with members matching the enabled state filters above.",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "ReactionTimestamps",
        name: "ReactionTimestamps",
        description: "Shows each reaction time in the reaction popout.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/reactionTimestamps/index.tsx",
        authors: &["Kurt"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "ReadAllNotificationsButton",
        name: "ReadAllNotificationsButton",
        description: "Read all server notifications with a single button click!",
        origin: Origin::Vencord,
        source: "src/plugins/readAllNotificationsButton/index.tsx",
        authors: &["kemo", "krystalskullofficial"],
        default_on: false,
        settings: &[Setting {
            key: "compact",
            label: "Compact",
            description: "Show a small text button instead of a server list icon.",
            kind: Kind::Switch { default: false },
        }],
    },
    Def {
        id: "RecentDMSwitcher",
        name: "RecentDMSwitcher",
        description: "Ctrl+Tab between most recently used DMs (Ctrl+Shift+Tab reverse)",
        origin: Origin::Equicord,
        source: "src/equicordplugins/recentDMSwitcher/index.tsx",
        authors: &["mmeta"],
        default_on: false,
        settings: &[
            Setting {
                key: "visualStyle",
                label: "Visual Style",
                description: "Visual indicator style while cycling",
                kind: Kind::Select {
                    options: &[
                        ("Overlay (Alt+Tab style)", Lit::Str("overlay")),
                        ("Toast (status message)", Lit::Str("toast")),
                        ("Off", Lit::Str("off")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "overlayMode",
                label: "Overlay Mode",
                description: "Overlay content",
                kind: Kind::Select {
                    options: &[
                        ("Row of recent", Lit::Str("row")),
                        ("Current only", Lit::Str("current")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "amountOfUsers",
                label: "Amount Of Users",
                description: "Number of users to show in overlay",
                kind: Kind::Number {
                    default: 20.,
                    min: 10.,
                    max: 50.,
                    step: 10.,
                },
            },
            Setting {
                key: "overlayRowLength",
                label: "Overlay Row Length",
                description: "Number of recent DMs to show in row",
                kind: Kind::Number {
                    default: 5.,
                    min: 3.,
                    max: 7.,
                    step: 1.,
                },
            },
            Setting {
                key: "overlayShowAvatars",
                label: "Overlay Show Avatars",
                description: "Show avatars in overlay",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "toastDurationMs",
                label: "Toast Duration Ms",
                description: "Toast hide delay (ms)",
                kind: Kind::Number {
                    default: 600.,
                    min: 300.,
                    max: 2000.,
                    step: 100.,
                },
            },
        ],
    },
    Def {
        id: "RelationshipNotifier",
        name: "RelationshipNotifier",
        description: "Notifies you when a friend, group chat, or server removes you.",
        origin: Origin::Vencord,
        source: "src/plugins/relationshipNotifier/index.ts",
        authors: &["nick"],
        default_on: false,
        settings: &[
            Setting {
                key: "notices",
                label: "Notices",
                description: "Also show a notice at the top of your screen when removed (use this if you don't want to miss any notifications).",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "offlineRemovals",
                label: "Offline Removals",
                description: "Notify you when starting discord if you were removed while offline.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "friends",
                label: "Friends",
                description: "Notify when a friend removes you",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "friendRequestCancels",
                label: "Friend Request Cancels",
                description: "Notify when a friend request is cancelled",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "servers",
                label: "Servers",
                description: "Notify when removed from a server",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "groups",
                label: "Groups",
                description: "Notify when removed from a group chat",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "RemixRevived",
        name: "RemixRevived",
        description: "Brings back the Remix button to edit and send images",
        origin: Origin::Equicord,
        source: "src/equicordplugins/remix/index.tsx",
        authors: &["MrDiamond"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "RepeatMessages",
        name: "RepeatMessages",
        description: "Allows you to repeat messages quickly (Shift+click repeats as a reply).",
        origin: Origin::Equicord,
        source: "src/equicordplugins/repeatMessages/index.tsx",
        authors: &["tolgchu", "thororen"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "ReplaceGoogleSearch",
        name: "ReplaceGoogleSearch",
        description: "Replaces the Google search selection action with different engines.",
        origin: Origin::Vencord,
        source: "src/plugins/replaceGoogleSearch/index.tsx",
        authors: &["Moxxie", "Ethan"],
        default_on: false,
        settings: &[
            Setting {
                key: "customEngineName",
                label: "Custom Engine Name",
                description: "Name of the custom search engine.",
                kind: Kind::Text {
                    default: "",
                    max_len: 100,
                },
            },
            Setting {
                key: "customEngineURL",
                label: "Custom Engine URL",
                description: "URL prefix of your custom search engine (query appended at the end).",
                kind: Kind::Text {
                    default: "",
                    max_len: 500,
                },
            },
            Setting {
                key: "replacementEngine",
                label: "Replacement Engine",
                description: "Replace with a specific search engine instead of adding a submenu.",
                kind: Kind::Select {
                    options: &[
                        ("Off", Lit::Str("off")),
                        ("Custom Engine", Lit::Str("custom")),
                        ("Google", Lit::Str("Google")),
                        ("DuckDuckGo", Lit::Str("DuckDuckGo")),
                        ("Brave", Lit::Str("Brave")),
                        ("Bing", Lit::Str("Bing")),
                        ("Yahoo", Lit::Str("Yahoo")),
                        ("Yandex", Lit::Str("Yandex")),
                        ("GitHub", Lit::Str("GitHub")),
                        ("Reddit", Lit::Str("Reddit")),
                        ("Wikipedia", Lit::Str("Wikipedia")),
                        ("Startpage", Lit::Str("Startpage")),
                        ("Kagi", Lit::Str("Kagi")),
                    ],
                    default: 0,
                },
            },
        ],
    },
    Def {
        id: "ReplyPingControl",
        name: "ReplyPingControl",
        description: "Control whether to always or never get pinged on message replies, with whitelist and blacklist features",
        origin: Origin::Equicord,
        source: "src/equicordplugins/replyPingControl/index.ts",
        authors: &["ant0n", "MrDiamond", "Key"],
        default_on: false,
        settings: &[
            Setting {
                key: "alwaysPingOnReply",
                label: "Always Ping On Reply",
                description: "Always get pinged when someone replies to your messages",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "replyPingWhitelist",
                label: "Reply Ping Whitelist",
                description: "Comma-separated list of User IDs to always receive reply pings from",
                kind: Kind::Text {
                    default: "",
                    max_len: 10000,
                },
            },
            Setting {
                key: "replyPingBlacklist",
                label: "Reply Ping Blacklist",
                description: "Comma-separated list of User IDs to never receive reply pings from",
                kind: Kind::Text {
                    default: "",
                    max_len: 10000,
                },
            },
        ],
    },
    Def {
        id: "ReplyTimestamp",
        name: "ReplyTimestamp",
        description: "Shows a timestamp on replied-message previews",
        origin: Origin::Vencord,
        source: "src/plugins/replyTimestamp/index.tsx",
        authors: &["Kyuuhachi"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "RevealAllSpoilers",
        name: "RevealAllSpoilers",
        description: "Ctrl-click a spoiler to open every spoiler in its message, Ctrl+Shift-click for the whole channel.",
        origin: Origin::Vencord,
        source: "src/plugins/revealAllSpoilers/index.ts",
        authors: &["whqwert"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "ReverseImageSearch",
        name: "ReverseImageSearch",
        description: "Adds ImageSearch to image context menus.",
        origin: Origin::Vencord,
        source: "src/plugins/reverseImageSearch/index.tsx",
        authors: &["V", "Nuckyz"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "ReviewDB",
        name: "ReviewDB",
        description: "Review other users (Adds a new settings to profiles).",
        origin: Origin::Vencord,
        source: "src/plugins/reviewDB/index.tsx",
        authors: &["mantikafasi", "V"],
        default_on: false,
        settings: &[
            Setting {
                key: "notifyReviews",
                label: "Notify New Reviews",
                description: "Notify about new reviews on your profile on startup.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showWarning",
                label: "Show Warning",
                description: "Show warning to be respectful when reviewing users.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "hideTimestamps",
                label: "Hide Timestamps",
                description: "Hide review timestamps.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "hideBlockedUsers",
                label: "Hide Blocked Users",
                description: "Hide reviews written by blocked users.",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "RichMagnetLinks",
        name: "RichMagnetLinks",
        description: "Renders magnet links like message links",
        origin: Origin::Equicord,
        source: "src/equicordplugins/richMagnetLinks/index.tsx",
        authors: &["cassie", "mochie", "secp192k1"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "RichPresence",
        name: "RichPresence",
        description: "Unified rich presence hub for AudioBookShelf, osu!, stats.fm, Jellyfin, Plex, Navidrome, and Gensokyo Radio.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/richPresence/index.tsx",
        authors: &[
            "vMohammad",
            "AutumnVN",
            "Crxa",
            "SerStars",
            "ZcraftElite",
            "qouesm",
            "RyanCaoDev",
            "Prince527",
            "creations",
            "Star123451",
            "dev0xz02",
        ],
        default_on: false,
        settings: &[
            Setting {
                key: "enabled",
                label: "Enable Hub",
                description: "Enable unified rich presence updates.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "abs_enabled",
                label: "AudioBookShelf Enabled",
                description: "Poll AudioBookShelf for currently playing audiobooks.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "tosu_enabled",
                label: "tosu (osu!) Enabled",
                description: "Connect to local tosu WebSocket for osu! beatmap presence.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "sfm_enabled",
                label: "Stats.fm Enabled",
                description: "Poll Stats.fm public streams API for your current track.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "jf_enabled",
                label: "Jellyfin Enabled",
                description: "Poll Jellyfin /Sessions for active playback.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "gr_enabled",
                label: "Gensokyo Radio Enabled",
                description: "Display currently playing Gensokyo Radio broadcast track.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "nd_enabled",
                label: "Navidrome Enabled",
                description: "Poll Subsonic/Navidrome getNowPlaying for music playback.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "px_enabled",
                label: "Plex Enabled",
                description: "Poll Plex /status/sessions for active playback.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "abs_serverUrl",
                label: "AudioBookShelf Server URL",
                description: "Base URL of your AudioBookShelf server.",
                kind: Kind::Text {
                    default: "",
                    max_len: 512,
                },
            },
            Setting {
                key: "abs_username",
                label: "AudioBookShelf Username",
                description: "Optional AudioBookShelf username filter.",
                kind: Kind::Text {
                    default: "",
                    max_len: 128,
                },
            },
            Setting {
                key: "abs_password",
                label: "AudioBookShelf Token / Password",
                description: "Bearer token or password for AudioBookShelf.",
                kind: Kind::Text {
                    default: "",
                    max_len: 512,
                },
            },
            Setting {
                key: "sfm_username",
                label: "Stats.fm Username",
                description: "Your Stats.fm username or ID.",
                kind: Kind::Text {
                    default: "",
                    max_len: 128,
                },
            },
            Setting {
                key: "sfm_shareUsername",
                label: "Stats.fm Share Profile Link",
                description: "Include a button linking to your Stats.fm profile.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "sfm_shareSong",
                label: "Stats.fm Share Song",
                description: "Broadcast current Stats.fm track.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "sfm_hideWithSpotify",
                label: "Stats.fm Hide With Spotify",
                description: "Hide Stats.fm presence when Spotify activity is active.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "sfm_hideWithExternalRPC",
                label: "Stats.fm Hide With External RPC",
                description: "Hide Stats.fm presence when another RPC source is active.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "sfm_statusName",
                label: "Stats.fm Status Name",
                description: "Custom activity title when Stats.fm Name Format uses Status Name.",
                kind: Kind::Text {
                    default: "Stats.fm",
                    max_len: 128,
                },
            },
            Setting {
                key: "sfm_nameFormat",
                label: "Stats.fm Name Format",
                description: "How the Stats.fm activity title is formatted.",
                kind: Kind::Select {
                    options: &[
                        ("Status name", Lit::Str("status-name")),
                        ("Service name", Lit::Str("service-name")),
                        ("Artist - Song", Lit::Str("artist-first")),
                        ("Song - Artist", Lit::Str("song-first")),
                        ("Artist only", Lit::Str("artist")),
                        ("Song only", Lit::Str("song")),
                        ("Album only", Lit::Str("album")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "sfm_useListeningStatus",
                label: "Stats.fm Listening Status",
                description: "Use Listening activity type instead of Playing.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "sfm_missingArt",
                label: "Stats.fm Missing Art",
                description: "Fallback icon when cover art is unavailable.",
                kind: Kind::Select {
                    options: &[
                        ("Stats.fm Logo", Lit::Str("StatsFmLogo")),
                        ("Placeholder", Lit::Str("Placeholder")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "sfm_showLogo",
                label: "Stats.fm Show Logo",
                description: "Display Stats.fm small badge icon.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "sfm_alwaysHideArt",
                label: "Stats.fm Hide Art",
                description: "Do not include album art images.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "tosu_serverUrl",
                label: "tosu WebSocket URL",
                description: "Optional tosu WebSocket endpoint (defaults to ws://127.0.0.1:24050/ws).",
                kind: Kind::Text {
                    default: "",
                    max_len: 512,
                },
            },
            Setting {
                key: "tosu_privacyMode",
                label: "tosu Privacy Mode",
                description: "Hide beatmap title and difficulty in osu! status.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "jf_serverUrl",
                label: "Jellyfin Server URL",
                description: "Base URL of your Jellyfin server.",
                kind: Kind::Text {
                    default: "",
                    max_len: 512,
                },
            },
            Setting {
                key: "jf_apiKey",
                label: "Jellyfin API Key",
                description: "Jellyfin MediaBrowser API key.",
                kind: Kind::Text {
                    default: "",
                    max_len: 256,
                },
            },
            Setting {
                key: "jf_userId",
                label: "Jellyfin User ID / Name",
                description: "Jellyfin user ID or username to match sessions against.",
                kind: Kind::Text {
                    default: "",
                    max_len: 128,
                },
            },
            Setting {
                key: "jf_nameDisplay",
                label: "Jellyfin Name Display",
                description: "How the Jellyfin activity title is chosen.",
                kind: Kind::Select {
                    options: &[
                        ("Default (Jellyfin)", Lit::Str("default")),
                        ("Media Title", Lit::Str("title")),
                        ("Custom Name", Lit::Str("custom")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "jf_customName",
                label: "Jellyfin Custom Name",
                description: "Custom title used when Name Display is set to Custom Name.",
                kind: Kind::Text {
                    default: "",
                    max_len: 128,
                },
            },
            Setting {
                key: "jf_coverType",
                label: "Jellyfin Cover Type",
                description: "Show series poster or episode artwork.",
                kind: Kind::Select {
                    options: &[
                        ("Series poster", Lit::Str("series")),
                        ("Episode / item art", Lit::Str("item")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "jf_episodeFormat",
                label: "Jellyfin Episode Format",
                description: "Format season and episode numbers.",
                kind: Kind::Select {
                    options: &[
                        ("Long (Season 1, Episode 2)", Lit::Str("long")),
                        ("Short (S01E02)", Lit::Str("short")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "jf_showEpisodeName",
                label: "Jellyfin Show Episode Name",
                description: "Include episode title after the series name.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "jf_overrideType",
                label: "Jellyfin Activity Type Override",
                description: "Override the automatic Playing/Listening/Watching activity type.",
                kind: Kind::Select {
                    options: &[
                        ("Automatic", Lit::Str("off")),
                        ("Playing", Lit::Str("playing")),
                        ("Listening", Lit::Str("listening")),
                        ("Watching", Lit::Str("watching")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "jf_showPausedState",
                label: "Jellyfin Show Paused",
                description: "Keep showing Jellyfin status while playback is paused.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "jf_privacyMode",
                label: "Jellyfin Privacy Mode",
                description: "Hide artwork URLs when broadcasting Jellyfin sessions.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "px_serverUrl",
                label: "Plex Server URL",
                description: "Base URL of your Plex Media Server.",
                kind: Kind::Text {
                    default: "",
                    max_len: 512,
                },
            },
            Setting {
                key: "px_token",
                label: "Plex Token",
                description: "X-Plex-Token credential for your Plex server.",
                kind: Kind::Text {
                    default: "",
                    max_len: 256,
                },
            },
            Setting {
                key: "px_username",
                label: "Plex Username",
                description: "Plex account username to filter sessions.",
                kind: Kind::Text {
                    default: "",
                    max_len: 128,
                },
            },
            Setting {
                key: "px_showEpisodeName",
                label: "Plex Show Episode Name",
                description: "Include episode title on TV show presence.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "px_showCover",
                label: "Plex Show Cover",
                description: "Include Plex artwork thumbnail URL.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "px_showPausedState",
                label: "Plex Show Paused",
                description: "Keep showing Plex status while paused.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "px_privacyMode",
                label: "Plex Privacy Mode",
                description: "Hide cover artwork when broadcasting Plex.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "gr_refreshInterval",
                label: "Gensokyo Refresh Interval (s)",
                description: "How often to poll Gensokyo Radio (seconds).",
                kind: Kind::Number {
                    default: 15.0,
                    min: 5.0,
                    max: 120.0,
                    step: 5.0,
                },
            },
            Setting {
                key: "nd_serverUrl",
                label: "Navidrome Server URL",
                description: "Base URL of your Navidrome / Subsonic server.",
                kind: Kind::Text {
                    default: "",
                    max_len: 512,
                },
            },
            Setting {
                key: "nd_username",
                label: "Navidrome Username",
                description: "Subsonic username for authentication.",
                kind: Kind::Text {
                    default: "",
                    max_len: 128,
                },
            },
            Setting {
                key: "nd_password",
                label: "Navidrome Password",
                description: "Subsonic password hashed with a per-request salt.",
                kind: Kind::Text {
                    default: "",
                    max_len: 256,
                },
            },
            Setting {
                key: "nd_clientId",
                label: "Navidrome Client ID",
                description: "Optional Discord application ID override for Navidrome.",
                kind: Kind::Text {
                    default: "",
                    max_len: 64,
                },
            },
            Setting {
                key: "nd_showSmallImage",
                label: "Navidrome Small Image",
                description: "Include small Navidrome badge text/image.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "nd_showAlbum",
                label: "Navidrome Show Album",
                description: "Include album name in large image tooltip.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "nd_albumArtMode",
                label: "Navidrome Album Art Mode",
                description: "Where to fetch album art from.",
                kind: Kind::Select {
                    options: &[
                        ("None", Lit::Str("none")),
                        ("Instance (Subsonic)", Lit::Str("instance")),
                        ("Last.fm", Lit::Str("lastfm")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "nd_lastfmApiKey",
                label: "Navidrome Last.fm API Key",
                description: "Optional Last.fm API key when Album Art Mode is set to Last.fm.",
                kind: Kind::Text {
                    default: "",
                    max_len: 128,
                },
            },
            Setting {
                key: "nd_refreshInterval",
                label: "Navidrome Refresh Interval (s)",
                description: "How often to poll Navidrome (seconds).",
                kind: Kind::Number {
                    default: 10.0,
                    min: 5.0,
                    max: 120.0,
                    step: 5.0,
                },
            },
            Setting {
                key: "nd_activityType",
                label: "Navidrome Activity Type",
                description: "Discord activity type for Navidrome.",
                kind: Kind::Select {
                    options: &[
                        ("Playing", Lit::Int(0)),
                        ("Listening", Lit::Int(2)),
                        ("Watching", Lit::Int(3)),
                        ("Competing", Lit::Int(5)),
                    ],
                    default: 1,
                },
            },
            Setting {
                key: "nd_nameString",
                label: "Navidrome Name Format",
                description: "Template for the activity title ({song}, {artist}, {album}).",
                kind: Kind::Text {
                    default: "Navidrome",
                    max_len: 128,
                },
            },
            Setting {
                key: "nd_detailsString",
                label: "Navidrome Details Format",
                description: "Template for the top status line ({song}, {artist}, {album}).",
                kind: Kind::Text {
                    default: "{song}",
                    max_len: 128,
                },
            },
            Setting {
                key: "nd_stateString",
                label: "Navidrome State Format",
                description: "Template for the second status line ({song}, {artist}, {album}).",
                kind: Kind::Text {
                    default: "{artist}",
                    max_len: 128,
                },
            },
            Setting {
                key: "nd_largeTextString",
                label: "Navidrome Large Text Format",
                description: "Template for the large artwork hover text ({album}, {year}, {duration}).",
                kind: Kind::Text {
                    default: "{album}",
                    max_len: 128,
                },
            },
            Setting {
                key: "nd_statusDisplayType",
                label: "Navidrome Status Display",
                description: "Which field appears in your compact status summary.",
                kind: Kind::Select {
                    options: &[
                        ("Artist (State)", Lit::Str("artist")),
                        ("Off (Activity Name)", Lit::Str("off")),
                        ("Track (Details)", Lit::Str("track")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "nd_hideOnPause",
                label: "Navidrome Hide On Pause",
                description: "Clear Navidrome presence when playback is paused.",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "RoleColorEverywhere",
        name: "RoleColorEverywhere",
        description: "Adds the top role color anywhere possible",
        origin: Origin::Vencord,
        source: "src/plugins/roleColorEverywhere/index.tsx",
        authors: &[
            "King Fish",
            "lewisakura",
            "AutumnVN",
            "Kyuuhachi",
            "jamesbt365",
        ],
        default_on: false,
        settings: &[
            Setting {
                key: "chatMentions",
                label: "Chat Mentions",
                description: "Show role colors in chat mentions (including in the message box)",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "memberList",
                label: "Member List",
                description: "Show role colors in member list role headers",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "voiceUsers",
                label: "Voice Users",
                description: "Show role colors in the voice chat user list",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "reactorsList",
                label: "Reactors List",
                description: "Show role colors in the reactors list",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "pollResults",
                label: "Poll Results",
                description: "Show role colors in the poll results",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "colorChatMessages",
                label: "Color Chat Messages",
                description: "Color chat messages based on the author's role color",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "messageSaturation",
                label: "Message Saturation",
                description: "Intensity of message coloring.",
                kind: Kind::Number {
                    default: 30.,
                    min: 0.,
                    max: 100.,
                    step: 10.,
                },
            },
        ],
    },
    Def {
        id: "RPCEditor",
        name: "RPCEditor",
        description: "Edit the type and content of any Rich Presence",
        origin: Origin::Equicord,
        source: "src/equicordplugins/rpcEditor/index.tsx",
        authors: &["nyako", "nin0dev"],
        default_on: false,
        settings: &[Setting {
            key: "replacedAppIds",
            label: "Replaced Activities",
            description: "Rules for modifying Rich Presence / activity fields before sending",
            kind: Kind::List {
                fields: RPC_EDITOR_FIELDS,
                defaults: &[],
                trailing_empty: true,
                object_key: None,
            },
        }],
    },
    Def {
        id: "SaveFavoriteGIFs",
        name: "SaveFavoriteGIFs",
        description: "Export favorited GIF urls",
        origin: Origin::Equicord,
        source: "src/equicordplugins/saveFavoriteGIFs/index.tsx",
        authors: &["thororen"],
        default_on: false,
        settings: &[Setting {
            key: "showToolboxButton",
            label: "Show GIF Picker Button",
            description: "Show an export button in the GIF favorites picker",
            kind: Kind::Switch { default: true },
        }],
    },
    Def {
        id: "ScheduledMessages",
        name: "ScheduledMessages",
        description: "Schedule messages to be sent at a specific time or after a delay.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/scheduledMessages/index.tsx",
        authors: &["mmeta", "prism"],
        default_on: false,
        settings: &[
            Setting {
                key: "maxMessagesPerMinute",
                label: "Max Messages Per Minute",
                description: "Max scheduled messages per channel that can fire in the same minute.",
                kind: Kind::Number {
                    default: 3.,
                    min: 1.,
                    max: 5.,
                    step: 1.,
                },
            },
            Setting {
                key: "checkIntervalSeconds",
                label: "Check Interval (Seconds)",
                description: "How often to check for messages to send (seconds).",
                kind: Kind::Number {
                    default: 10.,
                    min: 5.,
                    max: 60.,
                    step: 5.,
                },
            },
            Setting {
                key: "showNotifications",
                label: "Show Notifications",
                description: "Show toast notifications when messages are sent.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showPhantomMessages",
                label: "Show Phantom Messages",
                description: "Show scheduled messages as phantom messages in chat.",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "ScreenRecorder",
        name: "ScreenRecorder",
        description: "Adds an option to record your screen and upload the recording to the channel",
        origin: Origin::Equicord,
        source: "src/equicordplugins/screenRecorder.equibop/index.tsx",
        authors: &["AutumnVN"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "SearchFix",
        name: "SearchFix",
        description: "Fixes the annoying \"We dropped the magnifying glass!\" error.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/searchFix/index.tsx",
        authors: &["Jaxx"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "SecretRingToneEnabler",
        name: "SecretRingToneEnabler",
        description: "Always play the secret version of the discord ringtone (except during special ringtone events)",
        origin: Origin::Vencord,
        source: "src/plugins/secretRingTone/index.ts",
        authors: &["Andrew-DLO", "Fiery", "RamziAH"],
        default_on: false,
        settings: &[Setting {
            key: "onlySnow",
            label: "Only Snow Halation",
            description: "Always play the Snow Halation variant instead of alternating.",
            kind: Kind::Switch { default: false },
        }],
    },
    Def {
        id: "SedEnhanced",
        name: "SedEnhanced",
        description: "Expands on Discord's rudimentary `sed` support.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/sedEnhanced/index.ts",
        authors: &["dawn", "Willow", "kat"],
        default_on: false,
        settings: &[Setting {
            key: "regexByDefault",
            label: "Regex By Default",
            description: "Inverts the `r` flag, so using the `r` flag enables non-regex mode, and omitting it uses regex mode.",
            kind: Kind::Switch { default: false },
        }],
    },
    Def {
        id: "SekaiStickers",
        name: "SekaiStickers",
        description: "Sekai Stickers built in discord originally from github.com/TheOriginalAyaka",
        origin: Origin::Equicord,
        source: "src/equicordplugins/sekaiStickers/index.tsx",
        authors: &["MaiKokain"],
        default_on: false,
        settings: &[Setting {
            key: "AutoCloseModal",
            label: "Auto Close Modal",
            description: "Auto close modal when done",
            kind: Kind::Switch { default: true },
        }],
    },
    Def {
        id: "SendTimestamps",
        name: "SendTimestamps",
        description: "Send timestamps easily via chat box button & text shortcuts. Read the extended description!",
        origin: Origin::Vencord,
        source: "src/plugins/sendTimestamps/index.tsx",
        authors: &["V", "\\GGTyler\\\\", "Grzesiek11"],
        default_on: false,
        settings: &[Setting {
            key: "replaceMessageContents",
            label: "Replace Message Contents",
            description: "Replace timestamps in message contents",
            kind: Kind::Switch { default: true },
        }],
    },
    Def {
        id: "ServerInfo",
        name: "ServerInfo",
        description: "Allows you to view info about a server",
        origin: Origin::Vencord,
        source: "src/plugins/serverInfo/index.tsx",
        authors: &["V", "Nuckyz", "Z1xus"],
        default_on: false,
        settings: &[Setting {
            key: "sorting",
            label: "Sorting",
            description: "Username or if applicable Display Name",
            kind: Kind::Select {
                options: &[
                    ("Username", Lit::Str("username")),
                    ("Display Name", Lit::Str("displayname")),
                    ("Dont Sort", Lit::Str("none")),
                ],
                default: 1,
            },
        }],
    },
    Def {
        id: "ServerListIndicators",
        name: "ServerListIndicators",
        description: "Add online friend count or server count in the server list.",
        origin: Origin::Vencord,
        source: "src/plugins/serverListIndicators/index.tsx",
        authors: &["rini", "Panniku"],
        default_on: false,
        settings: &[Setting {
            key: "mode",
            label: "Mode",
            description: "What the item counts.",
            kind: Kind::Select {
                options: &[
                    ("Only online friend count", Lit::Int(2)),
                    ("Only server count", Lit::Int(1)),
                    ("Both server and online friend counts", Lit::Int(3)),
                ],
                default: 0,
            },
        }],
    },
    Def {
        id: "ServerSearch",
        name: "ServerSearch",
        description: "Navigate your servers better with a quick search button",
        origin: Origin::Equicord,
        source: "src/equicordplugins/serverSearch/index.tsx",
        authors: &["camila314"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "ShikiCodeblocks",
        name: "ShikiCodeblocks",
        description: "Brings TextMate/VSCode color themes and language headers into code blocks.",
        origin: Origin::Vencord,
        source: "src/plugins/shikiCodeblocks.desktop/index.tsx",
        authors: &["Vap0r1ze"],
        default_on: false,
        settings: &[
            Setting {
                key: "theme",
                label: "Theme",
                description: "VSCode color theme applied to code blocks.",
                kind: Kind::Select {
                    options: &[
                        ("Dark Plus", Lit::Str("https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/dark-plus.json")),
                        ("Light Plus", Lit::Str("https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/light-plus.json")),
                        ("Catppuccin Mocha", Lit::Str("https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/catppuccin-mocha.json")),
                        ("Dracula", Lit::Str("https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/dracula.json")),
                        ("GitHub Dark", Lit::Str("https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/github-dark.json")),
                        ("GitHub Light", Lit::Str("https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/github-light.json")),
                        ("Gruvbox Dark", Lit::Str("https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/gruvbox-dark-medium.json")),
                        ("Material Darker", Lit::Str("https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/material-theme-darker.json")),
                        ("Monokai", Lit::Str("https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/monokai.json")),
                        ("Nord", Lit::Str("https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/nord.json")),
                        ("One Dark Pro", Lit::Str("https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/one-dark-pro.json")),
                        ("Rose Pine", Lit::Str("https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/rose-pine.json")),
                        ("Solarized Dark", Lit::Str("https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/solarized-dark.json")),
                        ("Solarized Light", Lit::Str("https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/solarized-light.json")),
                        ("Tokyo Night", Lit::Str("https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/tokyo-night.json")),
                        ("Vitesse Dark", Lit::Str("https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/vitesse-dark.json")),
                        ("Ayu Dark", Lit::Str("https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/ayu-dark.json")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "customTheme",
                label: "Custom Theme URL",
                description: "Direct URL to a VSCode .json theme file (overrides Theme preset).",
                kind: Kind::Text {
                    default: "",
                    max_len: 512,
                },
            },
            Setting {
                key: "tryDiscordHighlighter",
                label: "Built-in Highlighter Fallback",
                description: "When to prefer Discord's default syntax tokens over Shiki tokens.",
                kind: Kind::Select {
                    options: &[
                        ("Never", Lit::Str("NEVER")),
                        ("Secondary (unsupported languages)", Lit::Str("SECONDARY")),
                        ("Primary (prefer built-in tokens)", Lit::Str("PRIMARY")),
                        ("Always", Lit::Str("ALWAYS")),
                    ],
                    default: 1,
                },
            },
            Setting {
                key: "ignoredLanguages",
                label: "Ignored Languages",
                description: "Comma-separated code block languages left unstyled by Shiki.",
                kind: Kind::Text {
                    default: "ansi",
                    max_len: 512,
                },
            },
            Setting {
                key: "useDevIcon",
                label: "Language Icon",
                description: "Show a language icon badge in the code block header.",
                kind: Kind::Select {
                    options: &[
                        ("Disabled", Lit::Str("DISABLED")),
                        ("Monochrome", Lit::Str("GREYSCALE")),
                        ("Colored", Lit::Str("COLOR")),
                    ],
                    default: 1,
                },
            },
            Setting {
                key: "bgOpacity",
                label: "Background Opacity",
                description: "Code block background opacity percentage (0-100).",
                kind: Kind::Number {
                    default: 100.0,
                    min: 0.0,
                    max: 100.0,
                    step: 5.0,
                },
            },
        ],
    },
    Def {
        id: "ShowAllMessageButtons",
        name: "ShowAllMessageButtons",
        description: "Always show all message buttons no matter if you are holding the shift key or not.",
        origin: Origin::Vencord,
        source: "src/plugins/showAllMessageButtons/index.ts",
        authors: &["Nuckyz"],
        default_on: false,
        settings: &[
            Setting {
                key: "noShiftDelete",
                label: "No Shift Delete",
                description: "Remove requirement to hold shift for deleting a message.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "noShiftPin",
                label: "No Shift Pin",
                description: "Remove requirement to hold shift for pinning a message.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "noQuickReacts",
                label: "No Quick Reacts",
                description: "Hide quick reacts. By default, showing the full menu hides quick react buttons.",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "ShowBadgesInChat",
        name: "ShowBadgesInChat",
        description: "Shows the message author's badges beside their name in chat.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/showBadgesInChat/index.tsx",
        authors: &["Inbestigator", "KrystalSkull"],
        default_on: false,
        settings: &[
            Setting {
                key: "showEquicordDonor",
                label: "Show Equicord Donor",
                description: "Enable to show Equicord Donor badges in chat.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "EquicordDonorPosition",
                label: "Equicord Donor Position",
                description: "The position of the Equicord Donor badges.",
                kind: Kind::Number {
                    default: 0.,
                    min: 0.,
                    max: 20.,
                    step: 1.,
                },
            },
            Setting {
                key: "showEquicordContributor",
                label: "Show Equicord Contributor",
                description: "Enable to show Equicord Contributor badges in chat.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "EquicordContributorPosition",
                label: "Equicord Contributor Position",
                description: "The position of the Equicord Contributor badge.",
                kind: Kind::Number {
                    default: 1.,
                    min: 0.,
                    max: 20.,
                    step: 1.,
                },
            },
            Setting {
                key: "showVencordDonor",
                label: "Show Vencord Donor",
                description: "Enable to show Vencord donor badges in chat.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "VencordDonorPosition",
                label: "Vencord Donor Position",
                description: "The position of the Vencord Donor badges.",
                kind: Kind::Number {
                    default: 4.,
                    min: 0.,
                    max: 20.,
                    step: 1.,
                },
            },
            Setting {
                key: "showVencordContributor",
                label: "Show Vencord Contributor",
                description: "Enable to show Vencord contributor badges in chat.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "VencordContributorPosition",
                label: "Vencord Contributor Position",
                description: "The position of the Vencord Contributor badge.",
                kind: Kind::Number {
                    default: 5.,
                    min: 0.,
                    max: 20.,
                    step: 1.,
                },
            },
            Setting {
                key: "showDiscordProfile",
                label: "Show Discord Profile",
                description: "Enable to show Discord profile badges in chat.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "DiscordProfilePosition",
                label: "Discord Profile Position",
                description: "The position of the Discord profile badges.",
                kind: Kind::Number {
                    default: 6.,
                    min: 0.,
                    max: 20.,
                    step: 1.,
                },
            },
            Setting {
                key: "showDiscordNitro",
                label: "Show Discord Nitro",
                description: "Enable to show Discord Nitro badges in chat.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "DiscordNitroPosition",
                label: "Discord Nitro Position",
                description: "The position of the Discord Nitro badge.",
                kind: Kind::Number {
                    default: 7.,
                    min: 0.,
                    max: 20.,
                    step: 1.,
                },
            },
        ],
    },
    Def {
        id: "ShowConnections",
        name: "ShowConnections",
        description: "Show connected accounts in user popouts and the DM sidebar.",
        origin: Origin::Vencord,
        source: "src/plugins/showConnections/index.tsx",
        authors: &["TheKodeToad"],
        default_on: false,
        settings: &[
            Setting {
                key: "iconSize",
                label: "Icon size (px)",
                description: "Icon size in pixels.",
                kind: Kind::Number {
                    default: 32.,
                    min: 1.,
                    max: 128.,
                    step: 1.,
                },
            },
            Setting {
                key: "iconSpacing",
                label: "Icon margin",
                description: "Space between the icons.",
                kind: Kind::Select {
                    options: &[
                        ("Compact", Lit::Int(0)),
                        ("Cozy", Lit::Int(1)),
                        ("Roomy", Lit::Int(2)),
                    ],
                    default: 1,
                },
            },
            Setting {
                key: "showGithubOrgs",
                label: "GitHub organizations",
                description: "Show GitHub organizations the user is a member of.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showOnModal",
                label: "In the full profile",
                description: "Show connected accounts in the full-size profile modal.",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "ShowHiddenThings",
        name: "ShowHiddenThings",
        description: "Displays various hidden & moderator-only things regardless of permissions.",
        origin: Origin::Vencord,
        source: "src/plugins/showHiddenThings/index.ts",
        authors: &["Dolfies"],
        default_on: false,
        settings: &[
            Setting {
                key: "showTimeouts",
                label: "Show Timeouts",
                description: "Show member timeout icons in chat.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showInvitesPaused",
                label: "Show Invites Paused",
                description: "Show the invites paused tooltip in the server list.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showModView",
                label: "Show Mod View",
                description: "Show the member mod view context menu item in all servers.",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "ShowMessageEmbeds",
        name: "ShowMessageEmbeds",
        description: "Adds a context menu option to show embeds for links that don't have one",
        origin: Origin::Equicord,
        source: "src/equicordplugins/showMessageEmbeds/index.tsx",
        authors: &["Suffocate"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "ShowMeYourName",
        name: "ShowMeYourName",
        description: "Display any permutation of custom nicknames, friend nicknames, server nicknames, display names, and usernames in chat.",
        origin: Origin::Equicord,
        source: "src/plugins/showMeYourName/index.tsx",
        authors: &["Riolubruh", "Kyuuhachi", "Grzesiek11"],
        default_on: false,
        settings: &[
            Setting {
                key: "messages",
                label: "Messages",
                description: "Display custom name format in messages.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "replies",
                label: "Replies",
                description: "Display custom name format in replies.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "mentions",
                label: "Mentions",
                description: "Display custom name format in mentions.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "typingIndicator",
                label: "Typing Indicator",
                description: "Display the first available name listed in your custom name format in the typing indicator.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "memberList",
                label: "Member List",
                description: "Display the first available name listed in your custom name format in the members list, DMs list, friends list, and Active Now.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "searchAutocomplete",
                label: "Search Autocomplete",
                description: "Display the first available name listed in your custom name format in mention and search autocomplete.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "profilePopout",
                label: "Profile Popout",
                description: "Display the first available name listed in your custom name format in profile popouts.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "voiceChannels",
                label: "Voice Channels",
                description: "Display the first available name listed in your custom name format in voice channels.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "reactions",
                label: "Reactions",
                description: "Display the first available name listed in your custom name format in reaction tooltips and popouts.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "styleDirectMessagesList",
                label: "Style DMs List",
                description: "Show display name effects on unselected DM entries without requiring hover.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "styleDirectMessagesMessages",
                label: "Style DM Messages",
                description: "Show display name effects on DM message authors without requiring hover.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "styleFriendsList",
                label: "Style Friends List",
                description: "Show display name effects on friends list entries without requiring hover.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "styleActiveNow",
                label: "Style Active Now",
                description: "Show display name effects on Active Now entries without requiring hover.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "discriminators",
                label: "Bot Discriminators",
                description: "Append discriminators to usernames for bots.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "hideDefaultAtSign",
                label: "Hide @ Sign",
                description: "Hide the default `@` symbol before names in mentions and replies.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "truncateAllNamesWithStreamerMode",
                label: "Streamer Mode Truncation",
                description: "Truncate all names, not just usernames, while in Streamer Mode.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "removeDuplicates",
                label: "Remove Duplicates",
                description: "If any of the names are equivalent, remove duplicates.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "ignoreFonts",
                label: "Ignore Custom Fonts",
                description: "Use default fonts for non-primary names.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "ignoreEffects",
                label: "Ignore Effects",
                description: "Use only the primary role color and omit display name effects for non-primary names.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "animateEffects",
                label: "Animate Effects",
                description: "Animate role gradients and display name effects on non-primary names.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "alwaysAnimateEffects",
                label: "Always Animate Effects",
                description: "Force display name effects to animate even without hover.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "gradientGlow",
                label: "Gradient Glow",
                description: "Add a glow to animated user gradients.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "nameSeparator",
                label: "Name Separator",
                description: "Separator used between displayed name parts.",
                kind: Kind::Text {
                    default: " ",
                    max_len: 32,
                },
            },
            Setting {
                key: "friendNameOnlyInDirectMessages",
                label: "Friend Name Only in DMs",
                description: "Only display friend names when in DMs, not in servers.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "customNameOnlyInDirectMessages",
                label: "Custom Name Only in DMs",
                description: "Only display custom names when in DMs, not in servers.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "includedNames",
                label: "Name Template",
                description: "Placeholders: {custom}, {friend}, {nick}, {display}, {user}. Supports fallbacks with commas and up to 3 prefix/suffix chars.",
                kind: Kind::Text {
                    default: "{custom, friend, nick} [{display}] (@{user})",
                    max_len: 160,
                },
            },
            Setting {
                key: "customNameColor",
                label: "Custom Name Color",
                description: "Color for {custom} when secondary (Role, Role+-N, or #hex).",
                kind: Kind::Text {
                    default: "Role-25",
                    max_len: 64,
                },
            },
            Setting {
                key: "friendNameColor",
                label: "Friend Name Color",
                description: "Color for {friend} when secondary (Role, Role+-N, or #hex).",
                kind: Kind::Text {
                    default: "Role-25",
                    max_len: 64,
                },
            },
            Setting {
                key: "nicknameColor",
                label: "Nickname Color",
                description: "Color for {nick} when secondary (Role, Role+-N, or #hex).",
                kind: Kind::Text {
                    default: "Role-25",
                    max_len: 64,
                },
            },
            Setting {
                key: "displayNameColor",
                label: "Display Name Color",
                description: "Color for {display} when secondary (Role, Role+-N, or #hex).",
                kind: Kind::Text {
                    default: "Role-25",
                    max_len: 64,
                },
            },
            Setting {
                key: "usernameColor",
                label: "Username Color",
                description: "Color for {user} when secondary (Role, Role+-N, or #hex).",
                kind: Kind::Text {
                    default: "Role-25",
                    max_len: 64,
                },
            },
            Setting {
                key: "triggerNameRerender",
                label: "Trigger Name Rerender",
                description: "Trigger a name rerender when toggled.",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "ShowRolesInChat",
        name: "ShowRolesInChat",
        description: "Shows a user's highest role next to their name in chat messages. Hide/show specific roles in their context menu (right-click).",
        origin: Origin::Equicord,
        source: "src/equicordplugins/showRolesInChat/index.tsx",
        authors: &["luca.beyer"],
        default_on: false,
        settings: &[
            Setting {
                key: "showBots",
                label: "Show Bots",
                description: "Show highest role next to bot messages.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "useRoleColor",
                label: "Use Role Color",
                description: "Tint the role icon using the role's color.",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "ShowSongName",
        name: "ShowSongName",
        description: "Shows song name instead of artist for Spotify activity",
        origin: Origin::Equicord,
        source: "src/equicordplugins/showSongName/index.tsx",
        authors: &["prism"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "ShowTimeoutDuration",
        name: "ShowTimeoutDuration",
        description: "Shows how much longer a user's timeout will last in the tooltip or next to the icon.",
        origin: Origin::Vencord,
        source: "src/plugins/showTimeoutDuration/index.tsx",
        authors: &["Ven", "Sqaaakoi"],
        default_on: false,
        settings: &[Setting {
            key: "displayStyle",
            label: "Display Style",
            description: "How to display the timeout duration.",
            kind: Kind::Select {
                options: &[
                    ("In the Tooltip", Lit::Str("tooltip")),
                    ("Next to the timeout icon", Lit::Str("ssalggnikool")),
                ],
                default: 1,
            },
        }],
    },
    Def {
        id: "SidebarChat",
        name: "SidebarChat",
        description: "Open a channel or DM in a secondary sidebar chat panel or popout.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/sidebarChat/index.tsx",
        authors: &["Joona", "justjxke"],
        default_on: false,
        settings: &[
            Setting {
                key: "persistSidebar",
                label: "Persist Sidebar Chat",
                description: "Keep the sidebar chat channel open across restarts.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "persistPopoutWindows",
                label: "Persist Popout Chats",
                description: "Restore open popout chat channels across restarts.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "popoutAlwaysOnTop",
                label: "Popout Always on Top",
                description: "Keep popout chat windows above other windows.",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "Signature",
        name: "Signature",
        description: "Automatically appends a signature line to the end of your messages.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/signature/index.tsx",
        authors: &["V", "rini", "Im_Banana", "krystalskullofficial"],
        default_on: false,
        settings: &[
            Setting {
                key: "name",
                label: "Signature",
                description: "Text appended as your signature.",
                kind: Kind::Text {
                    default: "a chronic discord user",
                    max_len: 200,
                },
            },
            Setting {
                key: "textHeader",
                label: "Text Header",
                description: "Prefix inserted before the signature (for example > or -#).",
                kind: Kind::Text {
                    default: ">",
                    max_len: 32,
                },
            },
            Setting {
                key: "showIcon",
                label: "Show Icon",
                description: "Show a quick toggle icon in the chat bar.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "contextMenu",
                label: "Context Menu",
                description: "Allow toggling Signature from the composer context menu.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "isEnabled",
                label: "Enabled",
                description: "Append signature to sent messages.",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "SilenceUsers",
        name: "SilenceUsers",
        description: "Silences @mention pings and server badge counts from specific users.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/silenceUsers/index.ts",
        authors: &["dka"],
        default_on: false,
        settings: &[Setting {
            key: "mutedUserIds",
            label: "Muted User IDs",
            description: "Comma-separated Discord user IDs to silence pings and server badge counts.",
            kind: Kind::Text {
                default: "",
                max_len: 4000,
            },
        }],
    },
    Def {
        id: "SilentMessageToggle",
        name: "SilentMessageToggle",
        description: "Adds a button to the chat bar to toggle sending a silent message.",
        origin: Origin::Vencord,
        source: "src/plugins/silentMessageToggle/index.tsx",
        authors: &["Nuckyz", "CatNoir", "Z1xus"],
        default_on: false,
        settings: &[
            Setting {
                key: "persistState",
                label: "Persist State",
                description: "How to persist the silent message toggle state",
                kind: Kind::Select {
                    options: &[
                        ("Don't persist (reset on channel change)", Lit::Str("none")),
                        ("Persist between channels", Lit::Str("channels")),
                        (
                            "Persist between channels and restarts",
                            Lit::Str("restarts"),
                        ),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "autoDisable",
                label: "Auto Disable",
                description: "Automatically disable the silent message toggle again after sending one",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "SilentTyping",
        name: "SilentTyping",
        description: "Hide that you are typing",
        origin: Origin::Vencord,
        source: "src/plugins/silentTyping/index.tsx",
        authors: &["V", "rini", "Im_Banana", "Etorix"],
        default_on: false,
        settings: &[
            Setting {
                key: "enabledGlobally",
                label: "Enabled Globally",
                description: "Toggle functionality of your own typing indicator globally.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "hideChatBoxTypingIndicators",
                label: "Hide Chat Box Typing Indicators",
                description: "Hide other users' typing indicators from above the chat bar.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "hideMembersListTypingIndicators",
                label: "Hide Members List Typing Indicators",
                description: "Hide other users' typing indicators from the members list.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "hideDmListTypingIndicators",
                label: "Hide Dm List Typing Indicators",
                description: "Hide typing indicators on conversations in the Direct Messages list.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "chatIcon",
                label: "Chat Icon",
                description: "Show an icon in the chat bar for modifying the plugin on the go.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "chatIconLeftClickAction",
                label: "Chat Icon Left Click Action",
                description: "What to do when left clicking the chat icon.",
                kind: Kind::Select {
                    options: SILENT_TYPING_CLICKS,
                    default: 1,
                },
            },
            Setting {
                key: "chatIconMiddleClickAction",
                label: "Chat Icon Middle Click Action",
                description: "What to do when middle clicking the chat icon.",
                kind: Kind::Select {
                    options: SILENT_TYPING_CLICKS,
                    default: 3,
                },
            },
            Setting {
                key: "chatIconRightClickAction",
                label: "Chat Icon Right Click Action",
                description: "What to do when right clicking the chat icon.",
                kind: Kind::Select {
                    options: SILENT_TYPING_CLICKS,
                    default: 0,
                },
            },
            Setting {
                key: "chatContextMenu",
                label: "Chat Context Menu",
                description: "Show a dropdown in the chat context menu to modify plugin settings on the go.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "defaultHidden",
                label: "Default Hidden",
                description: "If enabled, the plugin will hide your typing from others in any DMs/channels/guilds not listed in \"Disabled Locations\" below. If disabled, the plugin will show your typing to others for any DMs/channels/guilds not listed in \"Enabled Locations\" below.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "alwaysEnableInActiveVoiceChat",
                label: "Always Enable In Active Voice Chat",
                description: "Always allow your typing indicator to show when typing in a voice channel you are connected to.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "temporaryEnableThresholdServers",
                label: "Temporary Enable Threshold Servers",
                description: "Temporarily allow your typing indicator to show for this many seconds after sending a message in a server channel. If the typing indicator is already visible in the channel, this setting will have no effect.",
                kind: Kind::Number {
                    default: 0.,
                    min: 0.,
                    max: 3600.,
                    step: 1.,
                },
            },
            Setting {
                key: "temporaryEnableThresholdDirectMessages",
                label: "Temporary Enable Threshold Direct Messages",
                description: "Temporarily allow your typing indicator to show for this many seconds after sending a message in a DM or Group DM. If the typing indicator is already visible in the channel, this setting will have no effect.",
                kind: Kind::Number {
                    default: 0.,
                    min: 0.,
                    max: 3600.,
                    step: 1.,
                },
            },
            Setting {
                key: "enabledLocations",
                label: "Enabled Locations",
                description: "Enable functionality for these IDs. Accepts a comma separated list of DM IDs, channel IDs, and guild IDs. Only used if \"Default Hidden\" is disabled.",
                kind: Kind::Text {
                    default: "",
                    max_len: 10000,
                },
            },
            Setting {
                key: "disabledLocations",
                label: "Disabled Locations",
                description: "Disable functionality for these IDs. Accepts a comma separated list of DM IDs, channel IDs, and guild IDs. Only used if \"Default Hidden\" is enabled.",
                kind: Kind::Text {
                    default: "",
                    max_len: 10000,
                },
            },
        ],
    },
    Def {
        id: "Snowfall",
        name: "Snowfall",
        description: "Adds falling snow particles over the client window.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/snowfall/index.tsx",
        authors: &["Equicord"],
        default_on: false,
        settings: &[
            Setting {
                key: "typeOfSnow",
                label: "Type of Snow",
                description: "Change the type of snow displayed.",
                kind: Kind::Select {
                    options: &[
                        ("Solid (Highest Performance)", Lit::Str("solid")),
                        ("Text (Medium Performance)", Lit::Str("text")),
                        ("Image", Lit::Str("image")),
                    ],
                    default: 1,
                },
            },
            Setting {
                key: "maxSize",
                label: "Maximum Size",
                description: "Maximum snowflake size",
                kind: Kind::Number {
                    default: 30.,
                    min: 10.,
                    max: 50.,
                    step: 5.,
                },
            },
            Setting {
                key: "speed",
                label: "Snowfall Speed",
                description: "Snowfall speed (higher = faster fall)",
                kind: Kind::Number {
                    default: 50.,
                    min: 50.,
                    max: 500.,
                    step: 25.,
                },
            },
            Setting {
                key: "flakesPerSecond",
                label: "Flakes Per Second",
                description: "Snowflakes per second (higher = denser snowfall)",
                kind: Kind::Number {
                    default: 5.,
                    min: 1.,
                    max: 60.,
                    step: 1.,
                },
            },
        ],
    },
    Def {
        id: "SongLink",
        name: "SongLink",
        description: "Shows streaming platform links under music embeds via song.link.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/songLink.desktop/index.tsx",
        authors: &["nin0dev"],
        default_on: false,
        settings: &[
            Setting {
                key: "servicesSettings",
                label: "Streaming Services",
                description: "Enabled services and native desktop link behavior",
                kind: Kind::List {
                    fields: SONG_LINK_FIELDS,
                    defaults: &[
                        &[
                            ("service", Lit::Str("spotify")),
                            ("openInNative", Lit::Bool(true)),
                        ],
                        &[
                            ("service", Lit::Str("appleMusic")),
                            ("openInNative", Lit::Bool(true)),
                        ],
                        &[
                            ("service", Lit::Str("itunes")),
                            ("openInNative", Lit::Bool(true)),
                        ],
                        &[("service", Lit::Str("youtube"))],
                        &[("service", Lit::Str("youtubeMusic"))],
                        &[
                            ("service", Lit::Str("tidal")),
                            ("openInNative", Lit::Bool(true)),
                        ],
                        &[("service", Lit::Str("deezer"))],
                        &[("service", Lit::Str("amazonMusic"))],
                        &[("service", Lit::Str("soundcloud"))],
                        &[("service", Lit::Str("bandcamp"))],
                    ],
                    trailing_empty: true,
                    object_key: Some("service"),
                },
            },
            Setting {
                key: "userCountry",
                label: "Country",
                description: "Country used for lookup (Two letter country code)",
                kind: Kind::Text {
                    default: "US",
                    max_len: 8,
                },
            },
            Setting {
                key: "includeMetadata",
                label: "Include Metadata",
                description: "Include the track title and artist name as a header.",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "SongSpotlight",
        name: "SongSpotlight",
        description: "Show off songs on your profile",
        origin: Origin::Equicord,
        source: "src/equicordplugins/songSpotlight.desktop/index.tsx",
        authors: &["nexpid"],
        default_on: false,
        settings: &[
            Setting {
                key: "collapseSongList",
                label: "Collapse Song List",
                description: "Collapses the song list on user profiles to a button which opens a separate menu",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "profileSongsLimit",
                label: "Profile Songs Limit",
                description: "How many songs are shown when initially clicking on a user",
                kind: Kind::Number {
                    default: 6.,
                    min: 1.,
                    max: 6.,
                    step: 1.,
                },
            },
            Setting {
                key: "previewVolume",
                label: "Preview Volume",
                description: "Volume of song previews when played",
                kind: Kind::Number {
                    default: 100.,
                    min: 0.,
                    max: 100.,
                    step: 1.,
                },
            },
        ],
    },
    Def {
        id: "SortFriends",
        name: "SortFriends",
        description: "Sorts friend requests by date of receipt",
        origin: Origin::Vencord,
        source: "src/plugins/sortFriendRequests/index.tsx",
        authors: &["Megumin", "gii"],
        default_on: false,
        settings: &[Setting {
            key: "showDates",
            label: "Show Dates",
            description: "Show request receipt date on pending friend request rows.",
            kind: Kind::Switch { default: false },
        }],
    },
    Def {
        id: "SplitLargeMessages",
        name: "SplitLargeMessages",
        description: "Splits oversized messages into Discord-sized chunks before sending.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/splitLargeMessages/index.ts",
        authors: &["Reycko", "justjxke"],
        default_on: false,
        settings: &[
            Setting {
                key: "sendDelay",
                label: "Send Delay",
                description: "Minimum delay between each chunk in seconds.",
                kind: Kind::Number {
                    default: 1.,
                    min: 0.5,
                    max: 10.,
                    step: 0.5,
                },
            },
            Setting {
                key: "splitMode",
                label: "Split Mode",
                description: "Prefer this boundary when splitting a message.",
                kind: Kind::Select {
                    options: &[
                        ("Newlines", Lit::Str("newlines")),
                        ("Spaces", Lit::Str("spaces")),
                        ("Strict character limit", Lit::Str("characters")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "splitInSlowmode",
                label: "Split in Slowmode",
                description: "Allow splitting in slowmode when its delay is within the configured maximum.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "slowmodeMax",
                label: "Slowmode Max",
                description: "Maximum slowmode duration allowed when splitting messages.",
                kind: Kind::Number {
                    default: 5.,
                    min: 1.,
                    max: 30.,
                    step: 1.,
                },
            },
        ],
    },
    Def {
        id: "SpotifyCrack",
        name: "SpotifyCrack",
        description: "Free listen along, no auto-pausing in voice chat, and allows activity to continue playing when idling",
        origin: Origin::Vencord,
        source: "src/plugins/spotifyCrack/index.ts",
        authors: &["Cynosphere", "Nuckyz"],
        default_on: false,
        settings: &[
            Setting {
                key: "noSpotifyAutoPause",
                label: "No Spotify Auto Pause",
                description: "Disable Spotify auto-pause",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "keepSpotifyActivityOnIdle",
                label: "Keep Spotify Activity On Idle",
                description: "Keep Spotify activity playing when idling",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "SpotifyShareCommands",
        name: "SpotifyShareCommands",
        description: "Share your current Spotify track, album or artist via slash command (/track, /album, /artist)",
        origin: Origin::Vencord,
        source: "src/plugins/spotifyShareCommands/index.ts",
        authors: &["katlyn"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "StartupTimings",
        name: "StartupTimings",
        description: "Shows native client startup phase timings in plugin settings.",
        origin: Origin::Vencord,
        source: "src/plugins/startupTimings/index.tsx",
        authors: &["Megumin"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "StatusPresets",
        name: "StatusPresets",
        description: "Allows you to remember your statuses and set them later",
        origin: Origin::Equicord,
        source: "src/equicordplugins/statusPresets/index.tsx",
        authors: &["iamme"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "StatusWhileActive",
        name: "StatusWhileActive",
        description: "Automatically updates your online status when in a voice channel.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/statusWhileActive.desktop/index.ts",
        authors: &["smuki"],
        default_on: false,
        settings: &[Setting {
            key: "statusToSet",
            label: "Status To Set",
            description: "Status to set while in a voice channel.",
            kind: Kind::Select {
                options: &[
                    ("Online", Lit::Str("online")),
                    ("Idle", Lit::Str("idle")),
                    ("Do Not Disturb", Lit::Str("dnd")),
                    ("Invisible", Lit::Str("invisible")),
                ],
                default: 2,
            },
        }],
    },
    Def {
        id: "SteamStatusSync",
        name: "SteamStatusSync",
        description: "Sync your status to Steam! (Online, Away, Invisible, or Offline.)",
        origin: Origin::Equicord,
        source: "src/equicordplugins/steamStatusSync/index.tsx",
        authors: &["niko"],
        default_on: false,
        settings: &[
            Setting {
                key: "onlineStatus",
                label: "Online Status",
                description: "Steam status when on Online",
                kind: Kind::Select {
                    options: &[
                        ("Online", Lit::Str("online")),
                        ("Away", Lit::Str("away")),
                        ("Invisible", Lit::Str("invisible")),
                        ("Offline (Disconnect Steam Chat)", Lit::Str("offline")),
                        ("Disabled", Lit::Str("none")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "idleStatus",
                label: "Idle Status",
                description: "Steam status when on Idle",
                kind: Kind::Select {
                    options: &[
                        ("Online", Lit::Str("online")),
                        ("Away", Lit::Str("away")),
                        ("Invisible", Lit::Str("invisible")),
                        ("Offline (Disconnect Steam Chat)", Lit::Str("offline")),
                        ("Disabled", Lit::Str("none")),
                    ],
                    default: 1,
                },
            },
            Setting {
                key: "dndStatus",
                label: "Dnd Status",
                description: "Steam status when on Do Not Disturb",
                kind: Kind::Select {
                    options: &[
                        ("Online", Lit::Str("online")),
                        ("Away", Lit::Str("away")),
                        ("Invisible", Lit::Str("invisible")),
                        ("Offline (Disconnect Steam Chat)", Lit::Str("offline")),
                        ("Disabled", Lit::Str("none")),
                    ],
                    default: 4,
                },
            },
            Setting {
                key: "invisibleStatus",
                label: "Invisible Status",
                description: "Steam status when on Invisible",
                kind: Kind::Select {
                    options: &[
                        ("Online", Lit::Str("online")),
                        ("Away", Lit::Str("away")),
                        ("Invisible", Lit::Str("invisible")),
                        ("Offline (Disconnect Steam Chat)", Lit::Str("offline")),
                        ("Disabled", Lit::Str("none")),
                    ],
                    default: 2,
                },
            },
            Setting {
                key: "goInvisibleIfActivityIsHidden",
                label: "Go Invisible If Activity Is Hidden",
                description: "Always go invisible if hiding game activity on Discord",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "StickerBlocker",
        name: "StickerBlocker",
        description: "Allows you to block stickers from being displayed.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/stickerBlocker/index.tsx",
        authors: &["Samwich"],
        default_on: false,
        settings: &[
            Setting {
                key: "showGif",
                label: "Show GIF",
                description: "Whether to show the blocked sticker placeholder badge.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showMessage",
                label: "Show Blocked ID",
                description: "Whether to show a message detailing which sticker ID was blocked.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "showButton",
                label: "Show Unblock Button",
                description: "Whether to show a button to unblock the sticker.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "blockedStickers",
                label: "Blocked Stickers",
                description: "Comma-separated list of blocked sticker IDs.",
                kind: Kind::Text {
                    default: "",
                    max_len: 4000,
                },
            },
        ],
    },
    Def {
        id: "StickerPaste",
        name: "StickerPaste",
        description: "Makes picking a sticker insert it into the composer instead of sending immediately.",
        origin: Origin::Vencord,
        source: "src/plugins/stickerPaste/index.ts",
        authors: &["ImBanana"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "Streaks",
        name: "Streaks",
        description: "Shows a streak next to a user when you exchange DMs with them on consecutive days.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/streaks/index.tsx",
        authors: &["Moowi", "thororen"],
        default_on: false,
        settings: &[
            Setting {
                key: "showOnSelf",
                label: "Show On Self",
                description: "Show the streak on your own messages in DMs",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "showOutsideDMs",
                label: "Show Outside DMs",
                description: "Show streaks on messages outside DMs",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "eliteColor",
                label: "Elite Color",
                description: "Elite Streak Color (100+ days)",
                kind: Kind::Text {
                    default: "#9b39fe",
                    max_len: 32,
                },
            },
            Setting {
                key: "diamondColor",
                label: "Diamond Color",
                description: "Diamond Streak Color (60+ days)",
                kind: Kind::Text {
                    default: "#f7409c",
                    max_len: 32,
                },
            },
            Setting {
                key: "platinumColor",
                label: "Platinum Color",
                description: "Platinum Streak Color (45+ days)",
                kind: Kind::Text {
                    default: "#856bfe",
                    max_len: 32,
                },
            },
            Setting {
                key: "goldColor",
                label: "Gold Color",
                description: "Gold Streak Color (30+ days)",
                kind: Kind::Text {
                    default: "#f75340",
                    max_len: 32,
                },
            },
            Setting {
                key: "silverColor",
                label: "Silver Color",
                description: "Silver Streak Color (14+ days)",
                kind: Kind::Text {
                    default: "#f57b0b",
                    max_len: 32,
                },
            },
            Setting {
                key: "bronzeColor",
                label: "Bronze Color",
                description: "Bronze Streak Color (7+ days)",
                kind: Kind::Text {
                    default: "#b08d57",
                    max_len: 32,
                },
            },
            Setting {
                key: "defaultColor",
                label: "Default Color",
                description: "Default Streak Color (1+ days)",
                kind: Kind::Text {
                    default: "#f59e0b",
                    max_len: 32,
                },
            },
        ],
    },
    Def {
        id: "StreamerModeOn",
        name: "StreamerModeOn",
        description: "Automatically enables streamer mode when you start streaming in Discord",
        origin: Origin::Vencord,
        source: "src/plugins/streamerModeOnStream/index.ts",
        authors: &["icedmarina"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "StreamingCodecDisabler",
        name: "StreamingCodecDisabler",
        description: "Disable video codecs of your choice for streaming and cameras.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/streamingCodecDisabler/index.ts",
        authors: &["davidkra230"],
        default_on: false,
        settings: &[
            Setting {
                key: "disableAv1Codec",
                label: "Disable Av1 Codec",
                description: "Make Discord not consider using AV1 for streaming and cameras.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "disableH265Codec",
                label: "Disable H265 Codec",
                description: "Make Discord not consider using H265 for streaming and cameras.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "disableH264Codec",
                label: "Disable H264 Codec",
                description: "Make Discord not consider using H264 for streaming and cameras.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "disableVP8Codec",
                label: "Disable VP8 Codec",
                description: "Make Discord not consider using VP8 for streaming and cameras.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "disableVP9Codec",
                label: "Disable VP9 Codec",
                description: "Make Discord not consider using VP9 for streaming and cameras.",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "SuperReactionTweaks",
        name: "SuperReactionTweaks",
        description: "Customize the limit of Super Reactions playing at once, and super react by default",
        origin: Origin::Vencord,
        source: "src/plugins/superReactionTweaks/index.ts",
        authors: &["Fiery", "ant0n"],
        default_on: false,
        settings: &[
            Setting {
                key: "superReactByDefault",
                label: "Super React By Default",
                description: "Reaction picker will default to Super Reactions",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "unlimitedSuperReactionPlaying",
                label: "Unlimited Super Reaction Playing",
                description: "Remove the limit on Super Reactions playing at once",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "superReactionPlayingLimit",
                label: "Super Reaction Playing Limit",
                description: "Max Super Reactions to play at once. 0 to disable playing Super Reactions",
                kind: Kind::Number {
                    default: 20.,
                    min: 0.,
                    max: 100.,
                    step: 1.,
                },
            },
        ],
    },
    Def {
        id: "TalkInReverse",
        name: "TalkInReverse",
        description: "Reverses message content before sending when enabled via the chat bar toggle.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/talkInReverse/index.tsx",
        authors: &["Tolgchu"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "TenorGifSearch",
        name: "GifProviderSwitcher",
        description: "Allows you to use Tenor or Giphy GIF search instead of Klipy",
        origin: Origin::Vencord,
        source: "src/plugins/gifProviderSwitcher/index.tsx",
        authors: &["Lunascape", "V"],
        default_on: false,
        settings: &[Setting {
            key: "provider",
            label: "Provider",
            description: "The GIF search the picker uses",
            kind: Kind::Select {
                options: &[
                    ("Tenor", Lit::Str("tenor")),
                    ("Giphy", Lit::Str("giphy")),
                    ("Klipy", Lit::Str("klipy")),
                ],
                default: 0,
            },
        }],
    },
    Def {
        id: "TextReplace",
        name: "TextReplace",
        description: "Replace text in your messages. You can find pre-made rules in the #textreplace-rules channel in Vencord's Server",
        origin: Origin::Vencord,
        source: "src/plugins/textReplace/index.tsx",
        authors: &["AutumnVN", "TheKodeToad", "Etorix", "Ape", "rot"],
        default_on: false,
        settings: &[
            Setting {
                key: "stringRules",
                label: "Simple Replacements",
                description: "Simple find and replace rules. For example, find 'brb' and replace it with 'be right back'",
                kind: Kind::List {
                    fields: TEXT_REPLACE_STRING_FIELDS,
                    defaults: &[],
                    trailing_empty: true,
                    object_key: None,
                },
            },
            Setting {
                key: "regexRules",
                label: "Regex Replacements",
                description: "More powerful replacements using Regular Expressions. This section is for advanced users. If you don't understand it, just ignore it",
                kind: Kind::List {
                    fields: TEXT_REPLACE_REGEX_FIELDS,
                    defaults: &[],
                    trailing_empty: true,
                    object_key: None,
                },
            },
        ],
    },
    Def {
        id: "TidalEmbeds",
        name: "TidalEmbeds",
        description: "Embeds TIDAL songs to make them playable in Discord.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/tidalEmbeds/index.tsx",
        authors: &["vmohammad"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "Timezones",
        name: "Timezones",
        description: "Shows the local time of users in profiles and message headers",
        origin: Origin::Equicord,
        source: "src/equicordplugins/timezones/index.tsx",
        authors: &["Aria", "creations"],
        default_on: false,
        settings: &[
            Setting {
                key: "showOwnTimezone",
                label: "Show Own Timezone",
                description: "Show your own timezone in profiles and message headers",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "twentyFourHourFormat",
                label: "24h Time",
                description: "Show time in 24h format",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "showTimezoneInfo",
                label: "Show Timezone Info",
                description: "Show timezone info next to time",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showMessageHeaderTime",
                label: "Show Message Header Time",
                description: "Show time in message headers",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "recipientTimezoneInDms",
                label: "Recipient Timezone in DMs",
                description: "In DMs, show the recipient's timezone on your messages",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "showProfileTime",
                label: "Show Profile Time",
                description: "Show time in profiles",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "useDatabase",
                label: "Use Database",
                description: "Enable database for getting user timezones",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "preferDatabaseOverLocal",
                label: "Prefer Database Over Local",
                description: "Prefer database over local storage for timezones",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showLocalTimezone",
                label: "Show Local Timezone",
                description: "Show Local Timezone instead of just local",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "databaseUrl",
                label: "Database URL",
                description: "Database URL for timezone lookup",
                kind: Kind::Text {
                    default: "https://timezone.creations.works",
                    max_len: 256,
                },
            },
            Setting {
                key: "askedTimezone",
                label: "Asked Timezone",
                description: "Whether the timezone database prompt was shown",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "Title",
        name: "Title",
        description: "Replaces the window title prefix",
        origin: Origin::Equicord,
        source: "src/equicordplugins/title/index.ts",
        authors: &["Kyuuhachi"],
        default_on: false,
        settings: &[Setting {
            key: "title",
            label: "Title",
            description: "Window title prefix",
            kind: Kind::Text {
                default: "Equicord",
                max_len: 120,
            },
        }],
    },
    Def {
        id: "ToastNotifications",
        name: "ToastNotifications",
        description: "Show a pop-up toast notification, configurable for DMs, group, friends, or guild channels.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/toastNotifications/index.tsx",
        authors: &["Skully", "Ethan", "Buzzy"],
        default_on: false,
        settings: &[
            Setting {
                key: "position",
                label: "Position",
                description: "The position of the toast notification.",
                kind: Kind::Select {
                    options: &[
                        ("Bottom Left", Lit::Str("bottom-left")),
                        ("Top Left", Lit::Str("top-left")),
                        ("Top Right", Lit::Str("top-right")),
                        ("Bottom Right", Lit::Str("bottom-right")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "timeout",
                label: "Timeout (s)",
                description: "Time in seconds notifications will be shown for.",
                kind: Kind::Number {
                    default: 5.,
                    min: 1.,
                    max: 15.,
                    step: 1.,
                },
            },
            Setting {
                key: "opacity",
                label: "Opacity (%)",
                description: "The visible opacity of the notification.",
                kind: Kind::Number {
                    default: 100.,
                    min: 10.,
                    max: 100.,
                    step: 10.,
                },
            },
            Setting {
                key: "maxNotifications",
                label: "Max Notifications",
                description: "Maximum number of notifications displayed at once.",
                kind: Kind::Number {
                    default: 3.,
                    min: 1.,
                    max: 5.,
                    step: 1.,
                },
            },
            Setting {
                key: "disableInStreamerMode",
                label: "Disable in Streamer Mode",
                description: "Do not show notifications when streamer mode is enabled.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "respectDoNotDisturb",
                label: "Respect Do Not Disturb",
                description: "Do not show notifications when your status is Do Not Disturb.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "directMessages",
                label: "Direct Messages",
                description: "Show notifications for direct messages.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "groupMessages",
                label: "Group Messages",
                description: "Show notifications for group messages.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "friendServerNotifications",
                label: "Friend Server Messages",
                description: "Show notifications when friends send messages in shared servers.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "ignoreUsers",
                label: "Ignore Users",
                description: "Comma-separated user IDs to ignore displaying notifications for.",
                kind: Kind::Text {
                    default: "",
                    max_len: 2000,
                },
            },
            Setting {
                key: "notifyFor",
                label: "Notify For Channels",
                description: "Comma-separated channel IDs to always receive notifications from.",
                kind: Kind::Text {
                    default: "",
                    max_len: 2000,
                },
            },
        ],
    },
    Def {
        id: "ToggleVideoBind",
        name: "ToggleVideoBind",
        description: "Adds a customizable bind to toggle webcam.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/toggleVideoBind/index.ts",
        authors: &["mochie"],
        default_on: false,
        settings: &[
            Setting {
                key: "keyBind",
                label: "Key Bind",
                description: "The key to toggle webcam when pressed.",
                kind: Kind::Text {
                    default: "KeyX",
                    max_len: 32,
                },
            },
            Setting {
                key: "reqCtrl",
                label: "Require Ctrl",
                description: "Require control to be held.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "reqShift",
                label: "Require Shift",
                description: "Require shift to be held.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "reqAlt",
                label: "Require Alt",
                description: "Require alt to be held.",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "ToneIndicators",
        name: "ToneIndicators",
        description: "Show tooltips for tone indicators like /srs, /gen, etc. in sent messages.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/toneIndicators/index.tsx",
        authors: &["justjxke"],
        default_on: false,
        settings: &[
            Setting {
                key: "prefix",
                label: "Prefix",
                description: "Prefix character(s) for tone indicators.",
                kind: Kind::Text {
                    default: "/",
                    max_len: 16,
                },
            },
            Setting {
                key: "customIndicators",
                label: "Custom Indicators",
                description: "Custom tone indicators (format: jk=Joking; srs=Serious)",
                kind: Kind::Text {
                    default: "",
                    max_len: 1000,
                },
            },
        ],
    },
    Def {
        id: "Translate",
        name: "Translate",
        description: "Translate messages with Google Translate, DeepL or Kagi.",
        origin: Origin::Vencord,
        source: "src/plugins/translate/index.tsx",
        authors: &["Ven", "AshtonMemer", "koish1"],
        default_on: false,
        settings: &[
            Setting {
                key: "receivedInput",
                label: "Received Source Language",
                description: "Language incoming messages are translated from",
                kind: Kind::Text {
                    default: "auto",
                    max_len: 16,
                },
            },
            Setting {
                key: "receivedOutput",
                label: "Received Target Language",
                description: "Language incoming messages are translated to",
                kind: Kind::Text {
                    default: "en",
                    max_len: 16,
                },
            },
            Setting {
                key: "sentInput",
                label: "Sent Source Language",
                description: "Language your messages are translated from",
                kind: Kind::Text {
                    default: "auto",
                    max_len: 16,
                },
            },
            Setting {
                key: "sentOutput",
                label: "Sent Target Language",
                description: "Language your messages are translated to",
                kind: Kind::Text {
                    default: "en",
                    max_len: 16,
                },
            },
            Setting {
                key: "service",
                label: "Translation Provider",
                description: "Translation provider",
                kind: Kind::Select {
                    options: &[
                        ("Google Translate", Lit::Str("google")),
                        ("DeepL Free - API key required", Lit::Str("deepl")),
                        ("DeepL Pro - API key required", Lit::Str("deepl-pro")),
                        ("Kagi Translate - API key required", Lit::Str("kagi")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "deeplApiKey",
                label: "DeepL API Key",
                description: "Your DeepL API key (from deepl.com/your-account)",
                kind: Kind::Text {
                    default: "",
                    max_len: 256,
                },
            },
            Setting {
                key: "kagiSession",
                label: "Kagi Session Token",
                description: "Your Kagi session token (from kagi.com/settings?p=user_details)",
                kind: Kind::Text {
                    default: "",
                    max_len: 256,
                },
            },
            Setting {
                key: "autoTranslate",
                label: "Auto Translate Sent Messages",
                description: "Automatically translate your messages before sending.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "showAutoTranslateTooltip",
                label: "Show Auto-Translate Tooltip",
                description: "Show a tooltip on the chat bar button when a message is auto-translated",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "Translate+",
        name: "Translate+",
        description: "Vencord's translate plugin but with support for artistic languages!",
        origin: Origin::Equicord,
        source: "src/equicordplugins/translatePlus/index.tsx",
        authors: &["V", "Prince527"],
        default_on: false,
        settings: &[
            Setting {
                key: "target",
                label: "Target",
                description: "Target language",
                kind: Kind::Text {
                    default: "en",
                    max_len: 200,
                },
            },
            Setting {
                key: "toki",
                label: "Toki",
                description: "Enable Toki Pona",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "sitelen",
                label: "Sitelen",
                description: "Enable Sitelen Pona",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "shavian",
                label: "Shavian",
                description: "Enable Shavian",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "TypingIndicator",
        name: "TypingIndicator",
        description: "Adds an indicator if someone is typing on a channel.",
        origin: Origin::Vencord,
        source: "src/plugins/typingIndicator/index.tsx",
        authors: &["Nuckyz", "fawn", "Sqaaakoi"],
        default_on: false,
        settings: &[
            Setting {
                key: "includeCurrentChannel",
                label: "Current channel",
                description: "Whether to show the typing indicator for the currently selected channel.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "includeMutedChannels",
                label: "Muted channels",
                description: "Whether to show the typing indicator for muted channels.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "includeIgnoredUsers",
                label: "Ignored users",
                description: "Whether to show the typing indicator for ignored users.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "includeBlockedUsers",
                label: "Blocked users",
                description: "Whether to show the typing indicator for blocked users.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "indicatorMode",
                label: "Indicator",
                description: "How should the indicator be displayed?",
                kind: Kind::Select {
                    options: &[
                        ("Avatars and animated dots", Lit::Int(3)),
                        ("Animated dots", Lit::Int(1)),
                        ("Avatars", Lit::Int(2)),
                    ],
                    default: 0,
                },
            },
        ],
    },
    Def {
        id: "TypingTweaks",
        name: "TypingTweaks",
        description: "Show avatars and role colours in the typing indicator",
        origin: Origin::Vencord,
        source: "src/plugins/typingTweaks/index.tsx",
        authors: &["zt", "sadan", "MrDiamond"],
        default_on: false,
        settings: &[
            Setting {
                key: "showAvatars",
                label: "Avatars",
                description: "Show avatars in the typing indicator",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showRoleColors",
                label: "Role colours",
                description: "Show role colors in the typing indicator",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "alternativeFormatting",
                label: "Alternative line",
                description: "Show a more useful message when several users are typing",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "amITyping",
                label: "Am I typing",
                description: "Shows you if other people can see you typing",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "Unindent",
        name: "Unindent",
        description: "Trims leading indentation from codeblocks",
        origin: Origin::Vencord,
        source: "src/plugins/unindent/index.ts",
        authors: &["V"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "UnitConverter",
        name: "UnitConverter",
        description: "Converts metric units to imperial units and vice versa.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/unitConverter/index.tsx",
        authors: &["sadan"],
        default_on: false,
        settings: &[Setting {
            key: "myUnits",
            label: "My Units",
            description: "The units you use and want measurements converted into.",
            kind: Kind::Select {
                options: &[
                    ("Imperial", Lit::Str("imperial")),
                    ("Metric", Lit::Str("metric")),
                ],
                default: 0,
            },
        }],
    },
    Def {
        id: "UniversalMention",
        name: "UniversalMention",
        description: "Mention any user in autocomplete regardless of channel access.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/universalMention/index.tsx",
        authors: &["justjxke"],
        default_on: false,
        settings: &[
            Setting {
                key: "globalMention",
                label: "Global Mention",
                description: "Mention users from any known server, not only the current channel.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "onlyDMUsers",
                label: "Only DM Users",
                description: "Restrict cross-server autocomplete to users you have DMs with.",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "UnlimitedAccounts",
        name: "UnlimitedAccounts",
        description: "Lets the account switcher hold more than five accounts.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/unlimitedAccounts/index.ts",
        authors: &["thororen"],
        default_on: false,
        settings: &[Setting {
            key: "maxAccounts",
            label: "Most accounts",
            description: "How many accounts the switcher keeps; 0 is no limit.",
            kind: Kind::Number {
                default: 0.,
                min: 0.,
                max: 100.,
                step: 1.,
            },
        }],
    },
    Def {
        id: "UnlockedAvatarZoom",
        name: "UnlockedAvatarZoom",
        description: "Allows you to zoom in further in the image crop tool when changing your avatar",
        origin: Origin::Vencord,
        source: "src/plugins/unlockedAvatarZoom/index.ts",
        authors: &["nakoyasha"],
        default_on: false,
        settings: &[Setting {
            key: "zoomMultiplier",
            label: "Zoom Multiplier",
            description: "Zoom multiplier",
            kind: Kind::Number {
                default: 4.,
                min: 2.,
                max: 16.,
                step: 1.,
            },
        }],
    },
    Def {
        id: "UnreadCountBadge",
        name: "UnreadCountBadge",
        description: "Shows unread message count badges on channels in the channel list",
        origin: Origin::Equicord,
        source: "src/equicordplugins/unreadBadgeCount/index.tsx",
        authors: &["Joona"],
        default_on: false,
        settings: &[
            Setting {
                key: "showOnMutedChannels",
                label: "Show On Muted Channels",
                description: "Show unread count badges on muted channels.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "notificationCountLimit",
                label: "Cap At 99+",
                description: "Display 99+ when unread count exceeds 99.",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "UnsuppressEmbeds",
        name: "UnsuppressEmbeds",
        description: "Adds a message context menu option to unsuppress or suppress embeds.",
        origin: Origin::Vencord,
        source: "src/plugins/unsuppressEmbeds/index.tsx",
        authors: &["rad", "HypedDomi"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "UrlHighlighter",
        name: "UrlHighlighter",
        description: "Highlights URLs in messages that match your patterns.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/urlHighlighter/index.tsx",
        authors: &["prism"],
        default_on: false,
        settings: &[
            Setting {
                key: "patterns",
                label: "URL Patterns",
                description: "URL patterns to highlight using glob patterns.",
                kind: Kind::List {
                    fields: URL_PATTERN_FIELDS,
                    defaults: &[],
                    trailing_empty: true,
                    object_key: None,
                },
            },
            Setting {
                key: "boldUrls",
                label: "Bold URLs",
                description: "Make highlighted URLs bold.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "highlightEmbeds",
                label: "Highlight Embeds",
                description: "Also highlight URLs in embed content.",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "UserMessagesPronouns",
        name: "UserMessagesPronouns",
        description: "Adds pronouns to chat user messages",
        origin: Origin::Vencord,
        source: "src/plugins/userMessagesPronouns/index.ts",
        authors: &["Tyman", "TheKodeToad", "V", "Elvyra"],
        default_on: false,
        settings: &[
            Setting {
                key: "pronounsFormat",
                label: "Pronouns format",
                description: "The format for pronouns to appear in chat",
                kind: Kind::Select {
                    options: &[
                        ("Lowercase", Lit::Str("LOWERCASE")),
                        ("Capitalized", Lit::Str("CAPITALIZED")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "showSelf",
                label: "Show yourself",
                description: "Enable or disable showing pronouns for yourself",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "UserPFP",
        name: "UserPFP",
        description: "Allows you to set local static or animated avatars for yourself and other users",
        origin: Origin::Equicord,
        source: "src/equicordplugins/userpfp/index.tsx",
        authors: &["Nexpid", "thororen", "soap phia", "sketchmyname"],
        default_on: false,
        settings: &[
            Setting {
                key: "overrideServerAvatars",
                label: "Override Server Avatars",
                description: "Override server avatars with custom avatars or the default user avatar if no custom avatar is set.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "preferNitro",
                label: "Prefer Nitro",
                description: "Which avatar to use if both default animated (Nitro) pfp and UserPFP avatars are present",
                kind: Kind::Select {
                    options: &[("UserPFP", Lit::Bool(false)), ("Nitro", Lit::Bool(true))],
                    default: 1,
                },
            },
            Setting {
                key: "databaseSource",
                label: "Database Source",
                description: "URL to load database from",
                kind: Kind::Text {
                    default: "https://userpfp.github.io/UserPFP/source/data.json",
                    max_len: 2000,
                },
            },
        ],
    },
    Def {
        id: "UserVoiceShow",
        name: "UserVoiceShow",
        description: "Shows an indicator when a user is in a Voice Channel",
        origin: Origin::Vencord,
        source: "src/plugins/userVoiceShow/index.tsx",
        authors: &["Nuckyz", "LordElias", "omaw"],
        default_on: false,
        settings: &[
            Setting {
                key: "showInUserProfileModal",
                label: "Show In User Profile Modal",
                description: "Show a user's Voice Channel indicator in their profile next to the name",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showInMemberList",
                label: "Show In Member List",
                description: "Show a user's Voice Channel indicator in the member and DMs list",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showInMessages",
                label: "Show In Messages",
                description: "Show a user's Voice Channel indicator in messages",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "USRBG",
        name: "USRBG",
        description: "Displays user banners from USRBG, allowing anyone to get a banner without Nitro",
        origin: Origin::Vencord,
        source: "src/plugins/usrbg/index.tsx",
        authors: &["AutumnVN", "katlyn", "pylix", "TheKodeToad"],
        default_on: false,
        settings: &[
            Setting {
                key: "nitroFirst",
                label: "Nitro First",
                description: "Banner to use if both Nitro and USRBG banners are present",
                kind: Kind::Select {
                    options: &[
                        ("Nitro banner", Lit::Bool(true)),
                        ("USRBG banner", Lit::Bool(false)),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "voiceBackground",
                label: "Voice Background",
                description: "Use USRBG banners as voice chat backgrounds",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "ValidReply",
        name: "ValidReply",
        description: "Fixes \"Message could not be loaded\" upon hovering over the reply",
        origin: Origin::Vencord,
        source: "src/plugins/validReply/index.ts",
        authors: &["newwares"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "ValidUser",
        name: "ValidUser",
        description: "Fix mentions for unknown users showing up as '@unknown-user' (hover over a mention to fix it)",
        origin: Origin::Vencord,
        source: "src/plugins/validUser/index.tsx",
        authors: &["V", "Dolfies"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "VcNarrator",
        name: "VcNarrator",
        description: "Announces when users join, leave, or move voice channels, or mute and deafen via text-to-speech.",
        origin: Origin::Vencord,
        source: "src/plugins/vcNarrator/index.tsx",
        authors: &["V"],
        default_on: false,
        settings: &[
            Setting {
                key: "volume",
                label: "Volume",
                description: "Narrator speech volume.",
                kind: Kind::Number {
                    default: 1.0,
                    min: 0.0,
                    max: 1.0,
                    step: 0.05,
                },
            },
            Setting {
                key: "rate",
                label: "Rate",
                description: "Narrator speech speed multiplier.",
                kind: Kind::Number {
                    default: 1.0,
                    min: 0.1,
                    max: 10.0,
                    step: 0.1,
                },
            },
            Setting {
                key: "sayOwnName",
                label: "Say Own Name",
                description: "Say your own username instead of 'you' for your voice events.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "latinOnly",
                label: "Only Speak Latin Characters",
                description: "Strip non-Latin characters from usernames and channel names before speaking.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "joinMessage",
                label: "Join Message",
                description: "Announcement template when a user joins (supports {{USER}}, {{DISPLAY_NAME}}, {{NICKNAME}}, {{CHANNEL}}).",
                kind: Kind::Text {
                    default: "{{USER}} joined",
                    max_len: 128,
                },
            },
            Setting {
                key: "leaveMessage",
                label: "Leave Message",
                description: "Announcement template when a user leaves voice chat.",
                kind: Kind::Text {
                    default: "{{USER}} left",
                    max_len: 128,
                },
            },
            Setting {
                key: "moveMessage",
                label: "Move Message",
                description: "Announcement template when a user moves to another voice channel.",
                kind: Kind::Text {
                    default: "{{USER}} moved to {{CHANNEL}}",
                    max_len: 128,
                },
            },
            Setting {
                key: "muteMessage",
                label: "Mute Message",
                description: "Announcement template when you mute your microphone.",
                kind: Kind::Text {
                    default: "{{USER}} muted",
                    max_len: 128,
                },
            },
            Setting {
                key: "unmuteMessage",
                label: "Unmute Message",
                description: "Announcement template when you unmute your microphone.",
                kind: Kind::Text {
                    default: "{{USER}} unmuted",
                    max_len: 128,
                },
            },
            Setting {
                key: "deafenMessage",
                label: "Deafen Message",
                description: "Announcement template when you deafen audio.",
                kind: Kind::Text {
                    default: "{{USER}} deafened",
                    max_len: 128,
                },
            },
            Setting {
                key: "undeafenMessage",
                label: "Undeafen Message",
                description: "Announcement template when you undeafen audio.",
                kind: Kind::Text {
                    default: "{{USER}} undeafened",
                    max_len: 128,
                },
            },
        ],
    },
    Def {
        id: "VCPanelSettings",
        name: "VCPanelSettings",
        description: "Control voice settings right from the voice panel",
        origin: Origin::Equicord,
        source: "src/equicordplugins/vcPanelSettings/index.tsx",
        authors: &["nin0dev"],
        default_on: false,
        settings: &[
            Setting {
                key: "uncollapseSettingsByDefault",
                label: "Uncollapse Settings By Default",
                description: "Automatically uncollapse voice settings by default",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "outputVolume",
                label: "Output Volume",
                description: "Show an output volume slider",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "inputVolume",
                label: "Input Volume",
                description: "Show an input volume slider",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "outputDevice",
                label: "Output Device",
                description: "Show an output device selector",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "inputDevice",
                label: "Input Device",
                description: "Show an input device selector",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "camera",
                label: "Camera",
                description: "Show a camera selector",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "showOutputVolumeHeader",
                label: "Show Output Volume Header",
                description: "Show header above output volume slider",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showInputVolumeHeader",
                label: "Show Input Volume Header",
                description: "Show header above input volume slider",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showOutputDeviceHeader",
                label: "Show Output Device Header",
                description: "Show header above output device selector",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "showInputDeviceHeader",
                label: "Show Input Device Header",
                description: "Show header above input device selector",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "showVideoDeviceHeader",
                label: "Show Video Device Header",
                description: "Show header above camera selector",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "ViewIcons",
        name: "ViewIcons",
        description: "Makes avatars and banners in user profiles clickable, adds View Icon/Banner/Avatar Decoration entries in the user, server and group channel context menu.",
        origin: Origin::Vencord,
        source: "src/plugins/viewIcons/index.tsx",
        authors: &["V", "TheKodeToad", "Nuckyz", "verticalsync."],
        default_on: false,
        settings: &[
            Setting {
                key: "format",
                label: "Format",
                description: "Choose the image format to use for non-animated images. Animated images will always use .webp",
                kind: Kind::Select {
                    options: &[
                        ("webp", Lit::Str("webp")),
                        ("png", Lit::Str("png")),
                        ("jpg", Lit::Str("jpg")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "imgSize",
                label: "Image Size",
                description: "The image size to use",
                kind: Kind::Select {
                    options: &[
                        ("128", Lit::Str("128")),
                        ("256", Lit::Str("256")),
                        ("512", Lit::Str("512")),
                        ("1024", Lit::Str("1024")),
                        ("2048", Lit::Str("2048")),
                        ("4096", Lit::Str("4096")),
                    ],
                    default: 3,
                },
            },
        ],
    },
    Def {
        id: "ViewRaw",
        name: "ViewRaw",
        description: "Copy and view the raw content or data of any message, channel, or guild.",
        origin: Origin::Vencord,
        source: "src/plugins/viewRaw/index.tsx",
        authors: &["King Fish", "V", "rad", "lillith"],
        default_on: false,
        settings: &[
            Setting {
                key: "clickMethod",
                label: "Click Method",
                description: "Which mouse button on the toolbar icon opens View Raw.",
                kind: Kind::Select {
                    options: &[
                        ("Left Click to view the raw content.", Lit::Str("Left")),
                        ("Right click to view the raw content.", Lit::Str("Right")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "messageContextMenu",
                label: "Message Context Menu",
                description: "Add View Raw and Copy Raw to the message context menu.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "sortKeys",
                label: "Sort Keys",
                description: "Sort JSON keys alphabetically.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "stripSensitiveData",
                label: "Strip Sensitive Data",
                description: "Remove email, phone, and token fields before display.",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "VoiceButtons",
        name: "VoiceButtons",
        description: "Quickly DM, mute, or deafen any user right from the voice-call panel.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/voiceButtons/index.tsx",
        authors: &["nicola02nb", "omaw"],
        default_on: false,
        settings: &[
            Setting {
                key: "showChatButton",
                label: "Show Chat Button",
                description: "Show the quick DM button.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showMuteButton",
                label: "Show Mute Button",
                description: "Show the quick mute button.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "showDeafenButton",
                label: "Show Deafen Button",
                description: "Show the quick deafen button.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "muteSoundboard",
                label: "Mute Soundboard On Deafen",
                description: "Also mute soundboard audio when local-deafening.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "disableVideo",
                label: "Disable Video On Deafen",
                description: "Also disable video when local-deafening.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "useServer",
                label: "Use Server Mute / Deafen",
                description: "Use server mute/deafen actions when permitted.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "serverSelf",
                label: "Server Action On Self",
                description: "Use server mute/deafen on yourself when enabled.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "showButtonsSelf",
                label: "Own User Buttons",
                description: "How buttons appear on your own voice row.",
                kind: Kind::Select {
                    options: &[
                        ("Display", Lit::Str("display")),
                        ("Hide", Lit::Str("hide")),
                        ("Disable", Lit::Str("disable")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "whichNameToShow",
                label: "Tooltip Name Format",
                description: "Which user name to display in button tooltips.",
                kind: Kind::Select {
                    options: &[
                        ("Both", Lit::Str("both")),
                        ("Global Name", Lit::Str("global")),
                        ("Username", Lit::Str("username")),
                    ],
                    default: 0,
                },
            },
            Setting {
                key: "buttonPosition",
                label: "Button Position",
                description: "Where voice buttons sit relative to voice icons.",
                kind: Kind::Select {
                    options: &[("Left", Lit::Str("left")), ("Right", Lit::Str("right"))],
                    default: 0,
                },
            },
        ],
    },
    Def {
        id: "VoiceChannelLog",
        name: "VoiceChannelLog",
        description: "Logs voice channel activity including joins, leaves, soundboard, mute, camera, screenshare, and more.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/voiceChannelLog/index.tsx",
        authors: &[
            "Sqaaakoi",
            "thororen",
            "verticalsync.",
            "Moxxie",
            "fres",
            "Amy",
        ],
        default_on: false,
        settings: &[
            Setting {
                key: "logJoinLeave",
                label: "Log Joins and Leaves",
                description: "Record users joining, moving between, and leaving voice channels",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "logSoundboard",
                label: "Log Soundboard",
                description: "Record soundboard effects played in voice channels",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "logMuteDeafen",
                label: "Log Mute and Deafen",
                description: "Record self and server mute or deafen changes",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "logVideo",
                label: "Log Camera",
                description: "Record camera on/off changes",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "logStream",
                label: "Log Screenshare",
                description: "Record Go Live screenshare start and stop changes",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "logActivity",
                label: "Log Activity",
                description: "Record stage requests and voice status changes",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "ignoreBlockedUsers",
                label: "Ignore Blocked Users",
                description: "Do not record events from blocked users",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "soundboardFileType",
                label: "Soundboard File Type",
                description: "Audio file extension used when downloading soundboard sounds",
                kind: Kind::Select {
                    options: VOICE_LOG_AUDIO_TYPES,
                    default: 0,
                },
            },
            Setting {
                key: "soundboardVolume",
                label: "Soundboard Volume",
                description: "Playback volume for soundboard previews in the log modal",
                kind: Kind::Number {
                    default: 0.5,
                    min: 0.,
                    max: 1.,
                    step: 0.05,
                },
            },
        ],
    },
    Def {
        id: "VoiceChatDoubleClick",
        name: "VoiceChatDoubleClick",
        description: "Join voice chats via double click instead of single click",
        origin: Origin::Vencord,
        source: "src/plugins/vcDoubleClick/index.ts",
        authors: &["V", "D3SOX", "sadan"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "VoiceChatUtilities",
        name: "VoiceChatUtilities",
        description: "This plugin allows you to perform multiple actions on an entire channel (move, mute, disconnect, etc.) (originally by dutake)",
        origin: Origin::Equicord,
        source: "src/equicordplugins/voiceChatUtils/index.tsx",
        authors: &["D3SOX", "nickwoah"],
        default_on: false,
        settings: &[
            Setting {
                key: "waitAfter",
                label: "Actions Before Wait",
                description: "Amount of API actions to perform before waiting (to avoid rate limits)",
                kind: Kind::Number {
                    default: 5.,
                    min: 1.,
                    max: 20.,
                    step: 1.,
                },
            },
            Setting {
                key: "waitSeconds",
                label: "Wait Seconds",
                description: "Time to wait between each action (in seconds)",
                kind: Kind::Number {
                    default: 2.,
                    min: 1.,
                    max: 10.,
                    step: 0.5,
                },
            },
        ],
    },
    Def {
        id: "VoiceDownload",
        name: "VoiceDownload",
        description: "Adds a download to voice messages. (Opens a new browser tab)",
        origin: Origin::Vencord,
        source: "src/plugins/voiceDownload/index.tsx",
        authors: &["puv"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "VoiceJoinMessages",
        name: "VoiceJoinMessages",
        description: "Recieve client-side ephemeral messages when your friends join voice channels",
        origin: Origin::Equicord,
        source: "src/equicordplugins/voiceJoinMessages/index.ts",
        authors: &["Sqaaakoi", "thororen"],
        default_on: false,
        settings: &[
            Setting {
                key: "friendDirectMessages",
                label: "Friend DM Notices",
                description: "Show local notices in friends' DMs when they join a voice channel.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "friendDirectMessagesShowMembers",
                label: "Show Other Members",
                description: "List other members currently in the voice channel.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "friendDirectMessagesShowMemberCount",
                label: "Show Member Count",
                description: "Show the count of other members in the voice channel.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "friendDirectMessagesSelf",
                label: "Notify Same Channel",
                description: "Show notices even when you are in the same voice channel.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "friendDirectMessagesSilent",
                label: "Silent Notices",
                description: "Mark generated local notices with the silent flag.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "allowedFriends",
                label: "Allowed Friend IDs",
                description: "Comma or space separated friend IDs (empty allows all friends).",
                kind: Kind::Text {
                    default: "",
                    max_len: 2048,
                },
            },
            Setting {
                key: "ignoredFriends",
                label: "Ignored Friend IDs",
                description: "Comma or space separated friend IDs to exclude.",
                kind: Kind::Text {
                    default: "",
                    max_len: 2048,
                },
            },
            Setting {
                key: "ignoreBlockedUsers",
                label: "Ignore Blocked Users",
                description: "Skip join notices for blocked users.",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "VoiceMessages",
        name: "VoiceMessages",
        description: "Allows you to send voice messages like on mobile. To do so, right click the upload button and click Send Voice Message",
        origin: Origin::Vencord,
        source: "src/plugins/voiceMessages/index.tsx",
        authors: &["V", "Vap0r1ze", "Nickyux"],
        default_on: false,
        settings: &[
            Setting {
                key: "noiseSuppression",
                label: "Noise Suppression",
                description: "Noise Suppression",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "echoCancellation",
                label: "Echo Cancellation",
                description: "Echo Cancellation",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "VoiceMessagesInBackground",
        name: "VoiceMessagesInBackground",
        description: "Keeps voice messages playing across chats with a synchronized mini player.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/voiceMessagesInBackground/index.tsx",
        authors: &["ELJoOker"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "VoiceMessageTranscriber",
        name: "VoiceMessageTranscriber",
        description: "On-device transcriptions for voice messages powered by Whisper",
        origin: Origin::Equicord,
        source: "src/equicordplugins/voiceMessageTranscriber.desktop/index.tsx",
        authors: &["sunnie", "_.tt"],
        default_on: false,
        settings: &[
            Setting {
                key: "embed",
                label: "Embed",
                description: "Display transcription directly in the voice message attachment instead of a modal.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "maintainHorizontal",
                label: "Maintain Horizontal",
                description: "Maintain horizontal size for the embedded transcription box and expand vertically.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "selectedModel",
                label: "Selected Model",
                description: "Model size.",
                kind: Kind::Select {
                    options: &[
                        (
                            "Tiny (Fastest, lowest accuracy)",
                            Lit::Str("onnx-community/whisper-tiny"),
                        ),
                        (
                            "Base (Recommended)",
                            Lit::Str("onnx-community/whisper-base"),
                        ),
                        ("Small", Lit::Str("onnx-community/whisper-small")),
                        (
                            "Large v3 Turbo (Best accuracy, GPU recommended)",
                            Lit::Str("onnx-community/whisper-large-v3-turbo"),
                        ),
                    ],
                    default: 1,
                },
            },
            Setting {
                key: "useGpu",
                label: "Use GPU",
                description: "Run the model on your GPU when supported. Much faster, and makes the larger models usable. Falls back to CPU if unavailable.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "quantized",
                label: "Quantized",
                description: "Use quantized models when running on CPU (smaller size, slight quality loss).",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "VoiceRejoin",
        name: "VoiceRejoin",
        description: "Rejoins DM/Server call automatically when restarting Discord.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/voiceRejoin/index.tsx",
        authors: &["omaw", "Key"],
        default_on: false,
        settings: &[
            Setting {
                key: "rejoinDelay",
                label: "Rejoin Delay (s)",
                description: "Seconds to wait before rejoining.",
                kind: Kind::Number {
                    default: 2.,
                    min: 1.,
                    max: 10.,
                    step: 1.,
                },
            },
            Setting {
                key: "rejoinTimeout",
                label: "Rejoin Timeout (s)",
                description: "Stop trying to rejoin after this many seconds since disconnect.",
                kind: Kind::Number {
                    default: 30.,
                    min: 5.,
                    max: 120.,
                    step: 5.,
                },
            },
            Setting {
                key: "preventReconnectIfCallEnded",
                label: "Prevent Reconnect If Call Ended",
                description: "Skip rejoining if nobody else is in the call.",
                kind: Kind::Select {
                    options: &[
                        ("None", Lit::Str("none")),
                        ("DMs only", Lit::Str("dms")),
                        ("Servers only", Lit::Str("servers")),
                        ("DMs and Servers", Lit::Str("both")),
                    ],
                    default: 3,
                },
            },
            Setting {
                key: "applyOnlyToDms",
                label: "Apply Only To DMs",
                description: "Only auto-rejoin DM and group DM calls.",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "VoiceStats",
        name: "VoiceStats",
        description: "Shows how long you've spent in voice with each user in their profile.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/voiceStats/index.tsx",
        authors: &["Moowi"],
        default_on: false,
        settings: &[],
    },
    Def {
        id: "VolumeBooster",
        name: "VolumeBooster",
        description: "Allows you to set the user and stream volume above the default maximum.",
        origin: Origin::Vencord,
        source: "src/plugins/volumeBooster/index.ts",
        authors: &["Nuckyz", "sadan"],
        default_on: false,
        settings: &[Setting {
            key: "multiplier",
            label: "Volume multiplier",
            description: "The User Volume and Stream Volume sliders reach their usual top times this.",
            kind: Kind::Number {
                default: 2.,
                min: 1.,
                max: 5.,
                step: 0.5,
            },
        }],
    },
    Def {
        id: "WaitForSlot",
        name: "WaitForSlot",
        description: "Automatically join a full voice channel when a slot opens.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/waitForSlot/index.tsx",
        authors: &["omaw", "prism"],
        default_on: false,
        settings: &[
            Setting {
                key: "autoJoin",
                label: "Auto Join",
                description: "Join the channel immediately instead of showing a notice.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "notificationSound",
                label: "Notification Sound",
                description: "Play a sound when a slot becomes available.",
                kind: Kind::Switch { default: true },
            },
        ],
    },
    Def {
        id: "WhitelistedEmojis",
        name: "WhitelistedEmojis",
        description: "Adds the ability to disable all message emojis except for a whitelisted set.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/whitelistedEmojis/index.tsx",
        authors: &["creations"],
        default_on: false,
        settings: &[
            Setting {
                key: "defaultEmojis",
                label: "Allow Default Emojis",
                description: "Allow standard Unicode emojis outside the whitelist",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "serverEmojis",
                label: "Allow Server Emojis",
                description: "Allow custom server emojis outside the whitelist",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "disableToasts",
                label: "Disable Notices",
                description: "Suppress whitelist change notices",
                kind: Kind::Switch { default: false },
            },
        ],
    },
    Def {
        id: "WhoReacted",
        name: "WhoReacted",
        description: "Renders the avatars of users who reacted to a message",
        origin: Origin::Vencord,
        source: "src/plugins/whoReacted/index.tsx",
        authors: &["V", "Kanna", "newwares", "paige"],
        default_on: false,
        settings: &[Setting {
            key: "clickableAvatars",
            label: "Clickable avatars",
            description: "While this is enabled, clicking a reacting user's avatar will open their profile instead of adding the reaction",
            kind: Kind::Switch { default: true },
        }],
    },
    Def {
        id: "WhosWatching",
        name: "WhosWatching",
        description: "Hover over the screenshare icon to view what users are watching your stream",
        origin: Origin::Equicord,
        source: "src/equicordplugins/whosWatching/index.tsx",
        authors: &["fres", "thororen"],
        default_on: false,
        settings: &[Setting {
            key: "showPanel",
            label: "Show Panel",
            description: "Show spectators under screenshare panel",
            kind: Kind::Switch { default: true },
        }],
    },
    Def {
        id: "WigglyText",
        name: "WigglyText",
        description: "Adds a new markdown formatting that makes text wiggly.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/wigglyText/index.tsx",
        authors: &["Nexpid"],
        default_on: false,
        settings: &[Setting {
            key: "intensity",
            label: "Wiggle Intensity",
            description: "Amplitude multiplier for animated wiggle text",
            kind: Kind::Number {
                default: 4.,
                min: 1.,
                max: 10.,
                step: 1.,
            },
        }],
    },
    Def {
        id: "WriteUpperCase",
        name: "WriteUpperCase",
        description: "Changes the first Letter of each Sentence in Message Inputs to Uppercase",
        origin: Origin::Equicord,
        source: "src/equicordplugins/writeUpperCase/index.ts",
        authors: &["Samwich", "krystalskullofficial"],
        default_on: false,
        settings: &[Setting {
            key: "blockedWords",
            label: "Blocked Words",
            description: "Strings not to capitilise (seperate with a comma)",
            kind: Kind::Text {
                default: "http, https, ok",
                max_len: 10000,
            },
        }],
    },
    Def {
        id: "XSOverlay",
        name: "XSOverlay",
        description: "Forwards Discord notifications to XSOverlay in VR.",
        origin: Origin::Vencord,
        source: "src/plugins/xsOverlay/index.tsx",
        authors: &["nyako"],
        default_on: false,
        settings: &[
            Setting {
                key: "webSocketPort",
                label: "WebSocket Port",
                description: "Localhost port XSOverlay listens on for WebSocket notifications.",
                kind: Kind::Number {
                    default: 42070.,
                    min: 1024.,
                    max: 65535.,
                    step: 1.,
                },
            },
            Setting {
                key: "preferUDP",
                label: "Prefer UDP",
                description: "Use UDP port 42069 instead of WebSocket.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "botNotifications",
                label: "Bot Notifications",
                description: "Forward notifications from bots.",
                kind: Kind::Switch { default: false },
            },
            Setting {
                key: "serverNotifications",
                label: "Server Notifications",
                description: "Forward notifications from server channels.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "dmNotifications",
                label: "DM Notifications",
                description: "Forward direct message notifications.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "groupDmNotifications",
                label: "Group DM Notifications",
                description: "Forward group DM notifications.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "callNotifications",
                label: "Call Notifications",
                description: "Forward incoming call notifications.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "pingColor",
                label: "Ping Color",
                description: "Hex color used for user and role mentions.",
                kind: Kind::Text {
                    default: "#7289da",
                    max_len: 16,
                },
            },
            Setting {
                key: "channelPingColor",
                label: "Channel Color",
                description: "Hex color used for channel mentions.",
                kind: Kind::Text {
                    default: "#8a2be2",
                    max_len: 16,
                },
            },
            Setting {
                key: "soundPath",
                label: "Sound Path",
                description: "Notification sound path or 'default' / 'warning' / 'error'.",
                kind: Kind::Text {
                    default: "default",
                    max_len: 512,
                },
            },
            Setting {
                key: "timeout",
                label: "Notification Duration",
                description: "Base timeout in seconds before notifications fade.",
                kind: Kind::Number {
                    default: 3.,
                    min: 0.5,
                    max: 30.,
                    step: 0.5,
                },
            },
            Setting {
                key: "lengthBasedTimeout",
                label: "Length-Based Timeout",
                description: "Extend notification duration based on message word count.",
                kind: Kind::Switch { default: true },
            },
            Setting {
                key: "opacity",
                label: "Opacity",
                description: "Opacity of the VR notification toast.",
                kind: Kind::Number {
                    default: 1.,
                    min: 0.1,
                    max: 1.,
                    step: 0.1,
                },
            },
            Setting {
                key: "volume",
                label: "Sound Volume",
                description: "Notification audio volume.",
                kind: Kind::Number {
                    default: 0.2,
                    min: 0.,
                    max: 1.,
                    step: 0.05,
                },
            },
        ],
    },
    Def {
        id: "ZipPreview",
        name: "ZipPreview",
        description: "Previews ZIP contents inside file attachments.",
        origin: Origin::Equicord,
        source: "src/equicordplugins/zipPreview/index.tsx",
        authors: &["justjxke"],
        default_on: false,
        settings: &[],
    },
];

#[cfg(test)]
mod tests {
    /// A fresh install has the plugins' master switch on and exactly one plugin on: MessageClickActions
    /// (double-click to edit). Everything else starts as the pinned client.
    #[test]
    fn only_message_click_actions_is_on_by_default() {
        let on: Vec<&str> = DEFS
            .iter()
            .filter(|def| def.default_on)
            .map(|def| def.id)
            .collect();
        assert_eq!(on, ["MessageClickActions"]);
    }

    use super::*;

    #[test]
    fn every_port_credits_the_authors_of_its_original() {
        let uncredited: Vec<&str> = DEFS
            .iter()
            .filter(|def| def.authors.is_empty() || def.authors.iter().any(|name| name.is_empty()))
            .map(|def| def.id)
            .collect();
        assert!(uncredited.is_empty(), "no authors: {uncredited:?}");
    }

    #[test]
    fn ids_are_unique_and_listed_by_name() {
        let ids: Vec<&str> = DEFS.iter().map(|def| def.id).collect();
        let mut sorted = ids.clone();
        sorted.sort_by_key(|id| id.to_ascii_lowercase());
        sorted.dedup();
        assert_eq!(ids, sorted);
    }

    #[test]
    fn every_default_is_a_valid_value_of_its_setting() {
        for def in DEFS {
            for setting in def.settings {
                let default = setting.default_value();
                assert_eq!(
                    setting.normalize(&default).as_ref(),
                    Some(&default),
                    "{}.{}",
                    def.id,
                    setting.key
                );
            }
        }
    }

    #[test]
    fn numbers_are_clamped_and_stepped_and_options_must_exist() {
        let number = Setting {
            key: "n",
            label: "",
            description: "",
            kind: Kind::Number {
                default: 2.,
                min: 1.,
                max: 5.,
                step: 0.5,
            },
        };
        assert_eq!(number.normalize(&Value::from(9)), Some(Value::from(5)));
        assert_eq!(number.normalize(&Value::from(2.3)), Some(Value::from(2.5)));
        assert_eq!(number.normalize(&Value::from("2")), None);
        let select = def("MessageClickActions")
            .unwrap()
            .setting("doubleClickAction")
            .unwrap();
        assert_eq!(
            select.normalize(&Value::from("REPLY")),
            Some(Value::from("REPLY"))
        );
        assert_eq!(select.normalize(&Value::from("SPIN")), None);
    }

    #[test]
    fn list_settings_normalize_arrays_and_keyed_objects_and_scramble() {
        const SCOPES: &[(&str, Lit)] = &[
            ("Mine", Lit::Str("myMessages")),
            ("All", Lit::Str("allMessages")),
        ];
        const RULE_FIELDS: &[ListField] = &[
            ListField {
                key: "find",
                label: "Find",
                description: "",
                kind: ListFieldKind::Text {
                    default: "",
                    max_len: 100,
                    placeholder: "Find",
                },
            },
            ListField {
                key: "scope",
                label: "Scope",
                description: "",
                kind: ListFieldKind::Select {
                    options: SCOPES,
                    default: 0,
                },
            },
            ListField {
                key: "enabled",
                label: "Enabled",
                description: "",
                kind: ListFieldKind::Switch { default: true },
            },
        ];
        let list = Setting {
            key: "rules",
            label: "Rules",
            description: "",
            kind: Kind::List {
                fields: RULE_FIELDS,
                defaults: &[],
                trailing_empty: true,
                object_key: None,
            },
        };
        assert_eq!(list.default_value(), serde_json::json!([]));
        let imported = serde_json::json!([{"find": "brb", "id": "ignored"}]);
        assert_eq!(
            list.normalize(&imported),
            Some(serde_json::json!([{"find": "brb", "scope": "myMessages", "enabled": true}]))
        );
        assert_eq!(
            list.normalize(&serde_json::json!([{"find": "x", "scope": "bad"}])),
            None
        );
        assert_eq!(list.normalize(&serde_json::json!("not a list")), None);
        let scrambled = list.scrambled();
        assert_ne!(scrambled, list.default_value());
        assert_eq!(list.normalize(&scrambled).as_ref(), Some(&scrambled));

        const TAGS: &[(&str, Lit)] = &[
            ("Webhook", Lit::Str("WEBHOOK")),
            ("Owner", Lit::Str("OWNER")),
        ];
        const TAG_FIELDS: &[ListField] = &[
            ListField {
                key: "tag",
                label: "Tag",
                description: "",
                kind: ListFieldKind::Select {
                    options: TAGS,
                    default: 0,
                },
            },
            ListField {
                key: "text",
                label: "Text",
                description: "",
                kind: ListFieldKind::Text {
                    default: "",
                    max_len: 32,
                    placeholder: "Tag text",
                },
            },
            ListField {
                key: "showInChat",
                label: "Show in messages",
                description: "",
                kind: ListFieldKind::Switch { default: true },
            },
        ];
        const TAG_DEFAULTS: &[&[(&str, Lit)]] = &[
            &[("tag", Lit::Str("WEBHOOK")), ("text", Lit::Str("Webhook"))],
            &[("tag", Lit::Str("OWNER")), ("text", Lit::Str("Owner"))],
        ];
        let keyed = Setting {
            key: "tagSettings",
            label: "Tags",
            description: "",
            kind: Kind::List {
                fields: TAG_FIELDS,
                defaults: TAG_DEFAULTS,
                trailing_empty: false,
                object_key: Some("tag"),
            },
        };
        let legacy = serde_json::json!({
            "OWNER": {"text": "Boss", "showInChat": false}
        });
        assert_eq!(
            keyed.normalize(&legacy),
            Some(serde_json::json!([
                {"tag": "WEBHOOK", "text": "Webhook", "showInChat": true},
                {"tag": "OWNER", "text": "Boss", "showInChat": false},
            ]))
        );
        let keyed_scrambled = keyed.scrambled();
        assert_ne!(keyed_scrambled, keyed.default_value());
        assert_eq!(
            keyed.normalize(&keyed_scrambled).as_ref(),
            Some(&keyed_scrambled)
        );
    }
}
