//! ShikiCodeblocks theme table, VSCode JSON theme parser, highlighter mode logic, and devicon mapping
//! (Vencord `src/plugins/shikiCodeblocks.desktop`, GPL-3.0-or-later).

use serde_json::Value;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

pub const ID: &str = "ShikiCodeblocks";

pub const DARK_PLUS_URL: &str = "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/dark-plus.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemePalette {
    pub bg: u32,
    pub fg: u32,
    pub keyword: u32,
    pub title: u32,
    pub namespace: u32,
    pub string: u32,
    pub number: u32,
    pub comment: u32,
    pub type_name: u32,
}

impl Default for ThemePalette {
    fn default() -> Self {
        DARK_PLUS
    }
}

const DARK_PLUS: ThemePalette = ThemePalette {
    bg: 0x1e1e1e,
    fg: 0xd4d4d4,
    keyword: 0x569cd6,
    title: 0xdcdcaa,
    namespace: 0xc586c0,
    string: 0xce9178,
    number: 0xb5cea8,
    comment: 0x6a9955,
    type_name: 0x4ec9b0,
};

const LIGHT_PLUS: ThemePalette = ThemePalette {
    bg: 0xffffff,
    fg: 0x000000,
    keyword: 0x0000ff,
    title: 0x795e26,
    namespace: 0xaf00db,
    string: 0xa31515,
    number: 0x098658,
    comment: 0x008000,
    type_name: 0x267f99,
};

const DRACULA: ThemePalette = ThemePalette {
    bg: 0x282a36,
    fg: 0xf8f8f2,
    keyword: 0xff79c6,
    title: 0x50fa7b,
    namespace: 0xffb86c,
    string: 0xf1fa8c,
    number: 0xbd93f9,
    comment: 0x6272a4,
    type_name: 0x8be9fd,
};

const GITHUB_DARK: ThemePalette = ThemePalette {
    bg: 0x24292e,
    fg: 0xe1e4e8,
    keyword: 0xf97583,
    title: 0xb392f0,
    namespace: 0x79b8ff,
    string: 0x9ecbff,
    number: 0x79b8ff,
    comment: 0x6a737d,
    type_name: 0xb392f0,
};

const GITHUB_LIGHT: ThemePalette = ThemePalette {
    bg: 0xffffff,
    fg: 0x24292e,
    keyword: 0xd73a49,
    title: 0x6f42c1,
    namespace: 0x005cc5,
    string: 0x032f62,
    number: 0x005cc5,
    comment: 0x6a737d,
    type_name: 0x6f42c1,
};

const MONOKAI: ThemePalette = ThemePalette {
    bg: 0x272822,
    fg: 0xf8f8f2,
    keyword: 0xf92672,
    title: 0xa6e22e,
    namespace: 0xfd971f,
    string: 0xe6db74,
    number: 0xae81ff,
    comment: 0x75715e,
    type_name: 0x66d9ef,
};

const NORD: ThemePalette = ThemePalette {
    bg: 0x2e3440,
    fg: 0xd8dee9,
    keyword: 0x81a1c1,
    title: 0x88c0d0,
    namespace: 0xebcb8b,
    string: 0xa3be8c,
    number: 0xb48ead,
    comment: 0x616e88,
    type_name: 0x8fbcbb,
};

const ONE_DARK_PRO: ThemePalette = ThemePalette {
    bg: 0x282c34,
    fg: 0xabb2bf,
    keyword: 0xc678dd,
    title: 0x61afef,
    namespace: 0xd19a66,
    string: 0x98c379,
    number: 0xd19a66,
    comment: 0x7f848e,
    type_name: 0xe5c07b,
};

const SOLARIZED_DARK: ThemePalette = ThemePalette {
    bg: 0x002b36,
    fg: 0x839496,
    keyword: 0x859900,
    title: 0x268bd2,
    namespace: 0xcb4b16,
    string: 0x2aa198,
    number: 0xd33682,
    comment: 0x586e75,
    type_name: 0xb58900,
};

const SOLARIZED_LIGHT: ThemePalette = ThemePalette {
    bg: 0xfdf6e3,
    fg: 0x657b83,
    keyword: 0x859900,
    title: 0x268bd2,
    namespace: 0xcb4b16,
    string: 0x2aa198,
    number: 0xd33682,
    comment: 0x93a1a1,
    type_name: 0xb58900,
};

const TOKYO_NIGHT: ThemePalette = ThemePalette {
    bg: 0x1a1b26,
    fg: 0xa9b1d6,
    keyword: 0xbb9af7,
    title: 0x7aa2f7,
    namespace: 0x7dcfff,
    string: 0x9ece6a,
    number: 0xff9e64,
    comment: 0x565f89,
    type_name: 0x2ac3de,
};

const CATPPUCCIN_MOCHA: ThemePalette = ThemePalette {
    bg: 0x1e1e2e,
    fg: 0xcdd6f4,
    keyword: 0xcba6f7,
    title: 0x89b4fa,
    namespace: 0x94e2d5,
    string: 0xa6e3a1,
    number: 0xfab387,
    comment: 0x6c7086,
    type_name: 0xf9e2af,
};

const ROSE_PINE: ThemePalette = ThemePalette {
    bg: 0x191724,
    fg: 0xe0def4,
    keyword: 0x31748f,
    title: 0xebbcba,
    namespace: 0xc4a7e7,
    string: 0xf6c177,
    number: 0xeb6f92,
    comment: 0x6e6a86,
    type_name: 0x9ccfd8,
};

const MATERIAL_DARKER: ThemePalette = ThemePalette {
    bg: 0x212121,
    fg: 0xeeffff,
    keyword: 0xc792ea,
    title: 0x82aaff,
    namespace: 0x89ddff,
    string: 0xc3e88d,
    number: 0xf78c6c,
    comment: 0x545454,
    type_name: 0xffcb6b,
};

const GRUVBOX_DARK: ThemePalette = ThemePalette {
    bg: 0x282828,
    fg: 0xebdbb2,
    keyword: 0xfb4934,
    title: 0xb8bb26,
    namespace: 0xfe8019,
    string: 0xb8bb26,
    number: 0xd3869b,
    comment: 0x928374,
    type_name: 0xfabd2f,
};

const AYU_DARK: ThemePalette = ThemePalette {
    bg: 0x0b0e14,
    fg: 0xbfbdb6,
    keyword: 0xff8f40,
    title: 0xffb454,
    namespace: 0x59c2ff,
    string: 0xaad94c,
    number: 0xd2a6ff,
    comment: 0x636a72,
    type_name: 0x39bae6,
};

const VITESSE_DARK: ThemePalette = ThemePalette {
    bg: 0x121212,
    fg: 0xdbd7ca,
    keyword: 0x4d9375,
    title: 0x80a665,
    namespace: 0x5da994,
    string: 0xc98a7d,
    number: 0x4c9a91,
    comment: 0x758575,
    type_name: 0x5da9a7,
};

const SHIKI_ROOT: &str = "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/";

static REMOTE_PALETTES: LazyLock<Mutex<HashMap<String, ThemePalette>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub fn preset_palette(url: &str) -> ThemePalette {
    let file = url
        .strip_prefix(SHIKI_ROOT)
        .unwrap_or(url)
        .to_ascii_lowercase();
    if file.contains("light-plus") {
        LIGHT_PLUS
    } else if file.contains("dracula") {
        DRACULA
    } else if file.contains("github-light") {
        GITHUB_LIGHT
    } else if file.contains("github-dark") {
        GITHUB_DARK
    } else if file.contains("monokai") {
        MONOKAI
    } else if file.contains("nord") {
        NORD
    } else if file.contains("one-dark-pro") {
        ONE_DARK_PRO
    } else if file.contains("solarized-light") {
        SOLARIZED_LIGHT
    } else if file.contains("solarized-dark") {
        SOLARIZED_DARK
    } else if file.contains("tokyo-night") {
        TOKYO_NIGHT
    } else if file.contains("catppuccin") {
        CATPPUCCIN_MOCHA
    } else if file.contains("rose-pine") {
        ROSE_PINE
    } else if file.contains("material-theme-darker") {
        MATERIAL_DARKER
    } else if file.contains("gruvbox") {
        GRUVBOX_DARK
    } else if file.contains("ayu") {
        AYU_DARK
    } else if file.contains("vitesse") {
        VITESSE_DARK
    } else {
        DARK_PLUS
    }
}

pub fn cached_remote_palette(url: &str) -> Option<ThemePalette> {
    REMOTE_PALETTES.lock().ok()?.get(url).copied()
}

pub fn store_remote_palette(url: &str, palette: ThemePalette) {
    if let Ok(mut map) = REMOTE_PALETTES.lock() {
        map.insert(url.to_owned(), palette);
    }
}

pub fn parse_hex_rgb(raw: &str) -> Option<u32> {
    let clean = raw.trim().strip_prefix('#')?;
    if clean.len() >= 6 {
        u32::from_str_radix(&clean[..6], 16).ok()
    } else {
        None
    }
}

pub fn parse_theme_json(bytes: &[u8]) -> Option<ThemePalette> {
    let val: Value = serde_json::from_slice(bytes).ok()?;
    let mut palette = DARK_PLUS;
    if let Some(bg) = val["colors"]["editor.background"]
        .as_str()
        .and_then(parse_hex_rgb)
    {
        palette.bg = bg;
    }
    if let Some(fg) = val["colors"]["editor.foreground"]
        .as_str()
        .and_then(parse_hex_rgb)
    {
        palette.fg = fg;
    }
    for rule in val["tokenColors"].as_array().into_iter().flatten() {
        let Some(hex) = rule["settings"]["foreground"]
            .as_str()
            .and_then(parse_hex_rgb)
        else {
            continue;
        };
        let scopes: Vec<&str> = match &rule["scope"] {
            Value::String(s) => s.split(',').map(str::trim).collect(),
            Value::Array(arr) => arr.iter().filter_map(Value::as_str).collect(),
            _ => continue,
        };
        for scope in scopes {
            let s = scope.to_ascii_lowercase();
            if s.starts_with("comment") {
                palette.comment = hex;
            } else if s.starts_with("string") {
                palette.string = hex;
            } else if s.starts_with("constant.numeric") {
                palette.number = hex;
            } else if s.starts_with("keyword") || s.starts_with("storage") {
                palette.keyword = hex;
            } else if s.starts_with("entity.name.function") || s.starts_with("support.function") {
                palette.title = hex;
            } else if s.starts_with("entity.name.type") || s.starts_with("support.type") {
                palette.type_name = hex;
            } else if s.starts_with("entity.name.namespace") || s.contains("macro") {
                palette.namespace = hex;
            }
        }
    }
    Some(palette)
}

pub fn language_ignored(language: Option<&str>, ignored_csv: &str) -> bool {
    let Some(lang) = language.map(str::trim).filter(|l| !l.is_empty()) else {
        return false;
    };
    ignored_csv
        .split([',', ' ', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .any(|item| item.eq_ignore_ascii_case(lang))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LanguageBadge {
    pub display_name: &'static str,
    pub short_code: &'static str,
    pub color: u32,
}

pub fn language_badge(lang: &str) -> Option<LanguageBadge> {
    let key = lang.trim().to_ascii_lowercase();
    let badge = match key.as_str() {
        "rs" | "rust" => LanguageBadge {
            display_name: "Rust",
            short_code: "RS",
            color: 0xdea584,
        },
        "py" | "python" => LanguageBadge {
            display_name: "Python",
            short_code: "PY",
            color: 0x3776ab,
        },
        "js" | "javascript" => LanguageBadge {
            display_name: "JavaScript",
            short_code: "JS",
            color: 0xf7df1e,
        },
        "ts" | "typescript" => LanguageBadge {
            display_name: "TypeScript",
            short_code: "TS",
            color: 0x3178c6,
        },
        "tsx" => LanguageBadge {
            display_name: "TSX",
            short_code: "TX",
            color: 0x3178c6,
        },
        "jsx" => LanguageBadge {
            display_name: "JSX",
            short_code: "JX",
            color: 0x61dafb,
        },
        "c" => LanguageBadge {
            display_name: "C",
            short_code: "C",
            color: 0x555555,
        },
        "cpp" | "c++" | "cc" => LanguageBadge {
            display_name: "C++",
            short_code: "C+",
            color: 0x00599c,
        },
        "cs" | "csharp" | "c#" => LanguageBadge {
            display_name: "C#",
            short_code: "C#",
            color: 0x239120,
        },
        "go" | "golang" => LanguageBadge {
            display_name: "Go",
            short_code: "GO",
            color: 0x00add8,
        },
        "java" => LanguageBadge {
            display_name: "Java",
            short_code: "JV",
            color: 0xed8b00,
        },
        "kt" | "kotlin" => LanguageBadge {
            display_name: "Kotlin",
            short_code: "KT",
            color: 0x7f52ff,
        },
        "swift" => LanguageBadge {
            display_name: "Swift",
            short_code: "SW",
            color: 0xf05138,
        },
        "rb" | "ruby" => LanguageBadge {
            display_name: "Ruby",
            short_code: "RB",
            color: 0xcc342d,
        },
        "php" => LanguageBadge {
            display_name: "PHP",
            short_code: "PH",
            color: 0x777bb4,
        },
        "html" => LanguageBadge {
            display_name: "HTML",
            short_code: "HT",
            color: 0xe34f26,
        },
        "css" => LanguageBadge {
            display_name: "CSS",
            short_code: "CS",
            color: 0x1572b6,
        },
        "scss" => LanguageBadge {
            display_name: "SCSS",
            short_code: "SC",
            color: 0xcc6699,
        },
        "json" | "jsonc" => LanguageBadge {
            display_name: "JSON",
            short_code: "{}",
            color: 0xfbc02d,
        },
        "yaml" | "yml" => LanguageBadge {
            display_name: "YAML",
            short_code: "YM",
            color: 0xcb171e,
        },
        "toml" => LanguageBadge {
            display_name: "TOML",
            short_code: "TM",
            color: 0x9c4221,
        },
        "md" | "markdown" => LanguageBadge {
            display_name: "Markdown",
            short_code: "MD",
            color: 0x9aa0a6,
        },
        "sh" | "bash" | "zsh" => LanguageBadge {
            display_name: "Bash",
            short_code: "$_",
            color: 0x4eaa25,
        },
        "ps1" | "powershell" | "pwsh" => LanguageBadge {
            display_name: "PowerShell",
            short_code: "PS",
            color: 0x5391fe,
        },
        "sql" => LanguageBadge {
            display_name: "SQL",
            short_code: "SQ",
            color: 0xe38c00,
        },
        "lua" => LanguageBadge {
            display_name: "Lua",
            short_code: "LU",
            color: 0x2c2d72,
        },
        "zig" => LanguageBadge {
            display_name: "Zig",
            short_code: "ZG",
            color: 0xf7a41d,
        },
        "dockerfile" | "docker" => LanguageBadge {
            display_name: "Docker",
            short_code: "DK",
            color: 0x2496ed,
        },
        _ => return None,
    };
    Some(badge)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_custom_vscode_theme_json() {
        let json = br##"{
            "colors": {
                "editor.background": "#101112",
                "editor.foreground": "#FAFAFA"
            },
            "tokenColors": [
                { "scope": "keyword", "settings": { "foreground": "#FF00FF" } },
                { "scope": ["string", "comment"], "settings": { "foreground": "#00FF00" } }
            ]
        }"##;
        let palette = parse_theme_json(json).unwrap();
        assert_eq!(palette.bg, 0x101112);
        assert_eq!(palette.fg, 0xfafafa);
        assert_eq!(palette.keyword, 0xff00ff);
        assert_eq!(palette.comment, 0x00ff00);
    }

    #[test]
    fn matches_ignored_languages_case_insensitively() {
        assert!(language_ignored(Some("ANSI"), "ansi, diff"));
        assert!(!language_ignored(Some("rust"), "ansi, diff"));
    }
}
