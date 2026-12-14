//! GifProviderSwitcher (Vencord `src/plugins/gifProviderSwitcher`, formerly TenorGifSearch; GPL-3.0-or-later): the
//! GIF picker's search, trending results, category tiles and shares go to Tenor or Giphy (`provider`, Tenor by
//! default) instead of Discord's Klipy, the search field reads "Search Tenor", a provider dropdown sits beside the
//! picker's search field so the source can be changed live, and each GIF tile carries its source's badge (Tenor,
//! Giphy or Klipy, by its id or page's host) at its bottom left. Not part of the pinned client.
//!
//! GAP: selecting several providers at once (one provider at a time is active), search suggestions (the app's picker
//! shows none), and the `/tenor` command (the app has no GIF integration commands yet).

use crate::plugins::State;
use crate::plugins::gif_provider::Provider;
use serde_json::Value;

/// The backup's (and the registry's) name of the plugin.
const ID: &str = "TenorGifSearch";

/// The provider choices offered by the picker dropdown, in Vencord's order.
pub(in crate::ui) const PROVIDER_OPTIONS: [(&str, &str); 3] =
    [("tenor", "Tenor"), ("giphy", "Giphy"), ("klipy", "Klipy")];

fn provider_of(state: &State) -> Option<Option<Provider>> {
    if !state.is_on(ID) {
        return None;
    }
    let key = |name: &str| state.value(ID, name);
    Some(Provider::from_name(
        key("provider").as_str().unwrap_or("tenor"),
    ))
}

fn provider_key_of(state: &State) -> &'static str {
    match provider_of(state) {
        Some(Some(Provider::Tenor)) => "tenor",
        Some(Some(Provider::Giphy)) => "giphy",
        Some(None) | None => "klipy",
    }
}

/// Whether the GifProviderSwitcher plugin is active and the in-picker provider switcher should render.
pub(in crate::ui) fn gif_provider_switcher_on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(|state| state.is_on(ID))
}

/// Current effective GIF provider key (`"tenor"`, `"giphy"`, or `"klipy"`).
pub(in crate::ui) fn gif_provider_key() -> &'static str {
    if crate::plugins::bypassed() {
        return "klipy";
    }
    crate::plugins::with(provider_key_of)
}

/// Current active provider label (`"Tenor"`, `"Giphy"`, or `"Klipy"`).
pub(in crate::ui) fn gif_provider_label() -> &'static str {
    let key = gif_provider_key();
    PROVIDER_OPTIONS
        .iter()
        .find(|(k, _)| *k == key)
        .map_or("Klipy", |(_, label)| *label)
}

/// Persists a new provider selection (`"tenor"`, `"giphy"`, or `"klipy"`) to plugin settings.
pub(in crate::ui) fn set_gif_provider(key: &str) {
    let normalized = match key {
        "tenor" | "giphy" | "klipy" => key,
        _ => return,
    };
    crate::plugins::update(|state| {
        state.set_value(ID, "provider", &Value::from(normalized));
    });
}

/// `shouldReplace` and `provider`: Tenor or Giphy while the plugin is on and not set to Klipy.
pub(in crate::ui) fn gif_provider() -> Option<Provider> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(provider_of).flatten()
}

/// `renderProviderBadge`: the label of a GIF's source, while the plugin is on.
pub(in crate::ui) fn gif_provider_badge(id: &str, url: &str) -> Option<&'static str> {
    if crate::plugins::bypassed() || crate::plugins::with(provider_of).is_none() {
        return None;
    }
    let by_id = id.split(':').next().unwrap_or_default();
    let host = url::Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .unwrap_or_default();
    [("tenor", "Tenor"), ("giphy", "Giphy"), ("klipy", "Klipy")]
        .iter()
        .find(|(name, _)| {
            by_id == *name
                || host == format!("{name}.com")
                || host.ends_with(&format!(".{name}.com"))
        })
        .map(|(_, label)| *label)
}

/// The search field's placeholder ("Klipy" turned into the provider's name).
pub(in crate::ui) fn gif_provider_placeholder() -> Option<String> {
    gif_provider().map(|provider| format!("Search {}", provider.label()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_provider_and_badges_follow_the_original() {
        let mut state = State::default();
        assert_eq!(provider_of(&state), None);
        assert_eq!(provider_key_of(&state), "klipy");
        state.set_enabled(ID, true);
        assert_eq!(provider_of(&state), Some(Some(Provider::Tenor)));
        assert_eq!(provider_key_of(&state), "tenor");
        state.set_value(ID, "provider", &Value::from("giphy"));
        assert_eq!(provider_of(&state), Some(Some(Provider::Giphy)));
        assert_eq!(provider_key_of(&state), "giphy");
        state.set_value(ID, "provider", &Value::from("klipy"));
        assert_eq!(provider_of(&state), Some(None));
        assert_eq!(provider_key_of(&state), "klipy");
    }
}
