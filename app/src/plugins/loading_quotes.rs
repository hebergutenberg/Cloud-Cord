//! LoadingQuotes (`src/plugins/loadingQuotes`, GPL-3.0-or-later):
//! supplies custom and preset loading screen tips.

const FALLBACK_EMPTY_QUOTE: &str =
    "Did you really disable all loading quotes? What a buffoon you are...";

pub(crate) const PRESET_QUOTES: &[&str] = &[
    "Explode",
    "Read if cute",
    "Have a nice day!",
    "Starting Lightcord...",
    "Loading 0BDFDB.plugin.js...",
    "Installing BetterDiscord...",
    "h",
    "shhhhh did you know that you're my favorite user? But don't tell the others!!",
    "Today's video is sponsored by Raid Shadow Legends, one of the biggest mobile role-playing games of 2019 and it's totally free!",
    "Never gonna give you up, Never gonna let you down",
    "( \u{0361}\u{00b0} \u{035c}\u{0296} \u{0361}\u{00b0})",
    "(\u{ff89}\u{25d5}\u{30ee}\u{25d5})\u{ff89}*:\u{ff65}\u{ff9f}\u{2727}",
    "You look so pretty today!",
    "Thinking of a funny quote...",
    "3.141592653589793",
    "meow",
    "Welcome, friend",
    "If you, or someone you love, has Ligma, please see the Ligma health line at https://bit.ly/ligma_hotline",
    "Trans Rights",
    "I\u{2019}d just like to interject for a moment. What you\u{2019}re refering to as Linux, is in fact, GNU/Linux, or as I\u{2019}ve recently taken to calling it, GNU plus Linux.",
    "You're doing good today!",
    "Don't worry, it's nothing 9 cups of coffee couldn't solve!",
    "\u{fffd}(repeat like 30 times)",
    "a light amount of tomfoolery is okay",
    "do you love?",
    "horror",
    "so eepy",
    "So without further ado, let's just jump right into it!",
    "Dying is absolutely safe",
    "hey you! you're cute :))",
    "heya ~",
    "<:trolley:997086295010594867>",
    "Time is gone, space is insane. Here it comes, here again.",
    "sometimes it's okay to just guhhhhhhhhhhhhhh",
    "Welcome to nginx!",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Settings {
    pub replace_events: bool,
    pub enable_plugin_preset_quotes: bool,
    pub enable_discord_preset_quotes: bool,
    pub additional_quotes: String,
    pub additional_quotes_delimiter: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QuoteChoice<'a> {
    Official(usize),
    Custom(&'a str),
}

pub(crate) fn extra_quotes<'a>(additional: &'a str, delimiter: &'a str) -> Vec<&'a str> {
    if additional.is_empty() {
        return Vec::new();
    }
    if delimiter.is_empty() {
        return vec![additional];
    }
    additional
        .split(delimiter)
        .filter(|part| !part.is_empty())
        .collect()
}

pub(crate) fn pick_quote<'a>(
    cfg: &'a Settings,
    official_count: usize,
    seed: usize,
) -> QuoteChoice<'a> {
    let mut pool: Vec<QuoteChoice<'a>> = Vec::new();
    if cfg.enable_discord_preset_quotes {
        pool.extend((0..official_count).map(QuoteChoice::Official));
    }
    if cfg.enable_plugin_preset_quotes {
        pool.extend(PRESET_QUOTES.iter().copied().map(QuoteChoice::Custom));
    }
    pool.extend(
        extra_quotes(&cfg.additional_quotes, &cfg.additional_quotes_delimiter)
            .into_iter()
            .map(QuoteChoice::Custom),
    );
    if pool.is_empty() {
        return QuoteChoice::Custom(FALLBACK_EMPTY_QUOTE);
    }
    pool[seed % pool.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_presets_custom_quotes_and_empty_fallback() {
        let cfg = Settings {
            replace_events: true,
            enable_plugin_preset_quotes: false,
            enable_discord_preset_quotes: false,
            additional_quotes: "first|second||third".to_owned(),
            additional_quotes_delimiter: "|".to_owned(),
        };
        assert_eq!(pick_quote(&cfg, 59, 1), QuoteChoice::Custom("second"));

        let empty = Settings {
            replace_events: true,
            enable_plugin_preset_quotes: false,
            enable_discord_preset_quotes: false,
            additional_quotes: String::new(),
            additional_quotes_delimiter: "|".to_owned(),
        };
        assert_eq!(
            pick_quote(&empty, 59, 0),
            QuoteChoice::Custom(FALLBACK_EMPTY_QUOTE)
        );
    }
}
