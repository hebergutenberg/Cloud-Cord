//! GifProviderSwitcher's providers (Vencord `src/plugins/gifProviderSwitcher/tenor.ts` and `giphy.ts`,
//! GPL-3.0-or-later): the addresses of their search, trending, categories and share calls, and their answers turned
//! into the shapes of Discord's own GIF answers (`DiscordGif`, `TrendingCategoriesData`), so the picker reads them as
//! it reads Klipy's. The calls themselves go out from `net.rs`.

use serde_json::{Value, json};

/// The key the plugins' Tenor calls carry (taken by the original from the GBoard app).
const TENOR_KEY: &str = "3Z0688EVWYKH";
/// The key the plugin's Giphy calls carry (taken by the original from giphy.com).
const GIPHY_KEY: &str = "Gc7131jiJuvI7IdN0HZ1D7nh0ow5BU6g";
/// `MAX_PAGE_SIZE` of both.
pub(crate) const PAGE: u32 = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Provider {
    Tenor,
    Giphy,
}

impl Provider {
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        match name {
            "tenor" => Some(Self::Tenor),
            "giphy" => Some(Self::Giphy),
            _ => None,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Tenor => "Tenor",
            Self::Giphy => "Giphy",
        }
    }
}

/// What the picker asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Ask {
    /// The category tiles and the trending preview (`getCategories`).
    Categories,
    /// The trending results (`getTrending`).
    Trending,
    /// A search (`search`).
    Search(String),
    /// `registerShare` (Tenor; Giphy has none).
    Share { id: String, query: String },
}

fn encode(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

/// The address of one page of `ask` (`pos` for Tenor's next page, `offset` for Giphy's).
pub(crate) fn address(
    provider: Provider,
    ask: &Ask,
    limit: u32,
    pos: &str,
    offset: u32,
) -> Option<String> {
    match provider {
        Provider::Tenor => {
            let base = format!("https://api.tenor.com/v1{{}}?key={TENOR_KEY}&locale=en_us");
            let (path, extra) = match ask {
                Ask::Categories => ("/categories", "&type=featured".to_owned()),
                Ask::Trending => ("/trending", format!("&limit={limit}")),
                Ask::Search(query) => ("/search", format!("&q={}&limit={limit}", encode(query))),
                Ask::Share { id, query } => (
                    "/registershare",
                    format!("&id={}&q={}", encode(id), encode(query)),
                ),
            };
            let pos = if pos.is_empty() {
                String::new()
            } else {
                format!("&pos={}", encode(pos))
            };
            Some(base.replace("{}", path) + &extra + &pos)
        }
        Provider::Giphy => {
            let base = format!("https://api.giphy.com/v1{{}}?api_key={GIPHY_KEY}&lang=en");
            let (path, extra) = match ask {
                Ask::Categories => ("/gifs/categories", String::new()),
                Ask::Trending => ("/gifs/trending", format!("&limit={limit}&offset={offset}")),
                Ask::Search(query) => (
                    "/gifs/search",
                    format!("&q={}&limit={limit}&offset={offset}", encode(query)),
                ),
                Ask::Share { .. } => return None,
            };
            Some(base.replace("{}", path) + &extra)
        }
    }
}

fn is_webm_url(url: &str) -> bool {
    url.split(['?', '#'])
        .next()
        .is_some_and(|path| path.to_ascii_lowercase().ends_with(".webm"))
}

/// `toDiscordGif` of Tenor: prefers compact decodable image previews (`tinywebp` / `tinygif` / `nanogif`) in `src`
/// while retaining full-resolution `gif` in `gif_src`, never returning `.webm` in `src`.
pub(crate) fn tenor_gif(item: &Value) -> Option<Value> {
    let media = &item["media"][0];
    let gif = &media["gif"];
    let gif_url = gif["url"].as_str().filter(|u| !u.is_empty())?;
    let small = ["tinywebp", "tinygif", "nanogif", "mediumgif", "gif"]
        .into_iter()
        .map(|key| &media[key])
        .find(|entry| {
            entry["url"]
                .as_str()
                .is_some_and(|u| !u.is_empty() && !is_webm_url(u))
        })?;
    let dims = if small["dims"].as_array().is_some_and(|a| a.len() >= 2) {
        &small["dims"]
    } else if gif["dims"].as_array().is_some_and(|a| a.len() >= 2) {
        &gif["dims"]
    } else {
        &media["tinywebm"]["dims"]
    };
    let preview = small["preview"]
        .as_str()
        .or_else(|| gif["preview"].as_str())
        .or_else(|| media["tinywebm"]["preview"].as_str())
        .unwrap_or(gif_url);
    let title = item["title"]
        .as_str()
        .filter(|title| !title.is_empty())
        .or_else(|| item["h1_title"].as_str())
        .unwrap_or_default();
    Some(json!({
        "id": item["id"].as_str()?,
        "title": title,
        "url": item["itemurl"].as_str()?,
        "gif_src": gif_url,
        "src": small["url"].as_str()?,
        "width": dims[0],
        "height": dims[1],
        "preview": preview,
    }))
}

/// `toDiscordGif` of Giphy: prefers compact animated WebP (`fixed_width.webp` / `fixed_height.webp`) in `src` while
/// retaining full-resolution `original.url` in `gif_src`.
pub(crate) fn giphy_gif(item: &Value) -> Option<Value> {
    let images = &item["images"];
    let original = images["original"]["url"].as_str().filter(|u| !u.is_empty())?;
    let fixed_width = &images["fixed_width"];
    let fixed_height = &images["fixed_height"];
    fn non_empty(v: &Value) -> Option<&str> {
        v.as_str().filter(|u| !u.is_empty() && !is_webm_url(u))
    }
    let (src, sized) = if let Some(url) = non_empty(&fixed_width["webp"]) {
        (url, fixed_width)
    } else if let Some(url) = non_empty(&fixed_height["webp"]) {
        (url, fixed_height)
    } else if let Some(url) = non_empty(&fixed_width["url"]) {
        (url, fixed_width)
    } else if let Some(url) = non_empty(&fixed_height["url"]) {
        (url, fixed_height)
    } else if let Some(url) = non_empty(&fixed_height["mp4"]) {
        (url, fixed_height)
    } else {
        (original, &images["original"])
    };
    let dims = if sized["width"].as_str().is_some() && sized["height"].as_str().is_some() {
        sized
    } else if fixed_height["width"].as_str().is_some() && fixed_height["height"].as_str().is_some() {
        fixed_height
    } else {
        &images["original"]
    };
    let number = |value: &Value| value.as_str().and_then(|text| text.parse::<f64>().ok());
    Some(json!({
        "id": item["id"].as_str()?,
        "title": item["title"].as_str().unwrap_or_default(),
        "url": item["url"].as_str()?,
        "gif_src": original,
        "src": src,
        "width": number(&dims["width"]),
        "height": number(&dims["height"]),
        "preview": images["fixed_height_still"]["url"].as_str().unwrap_or(original),
    }))
}

/// `getCategories`: Discord's `{categories, gifs: [preview]}` shape, or `null` when there are none.
pub(crate) fn categories(provider: Provider, body: &Value) -> Value {
    let list: Vec<(String, String)> = match provider {
        Provider::Tenor => body["tags"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|tag| {
                Some((
                    tag["searchterm"].as_str()?.to_owned(),
                    tag["image"].as_str()?.to_owned(),
                ))
            })
            .collect(),
        Provider::Giphy => body["data"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|category| {
                let images = &category["gif"]["images"];
                Some((
                    category["name"].as_str()?.to_owned(),
                    images["fixed_width"]["webp"]
                        .as_str()
                        .or_else(|| images["fixed_height"]["webp"].as_str())
                        .or_else(|| images["fixed_height"]["url"].as_str())?
                        .to_owned(),
                ))
            })
            .collect(),
    };
    let Some((_, first)) = list.first() else {
        return Value::Null;
    };
    json!({
        "categories": list.iter().map(|(name, src)| json!({"name": name, "src": src})).collect::<Vec<_>>(),
        "gifs": [{"id": "trending-preview", "url": "", "src": first}],
    })
}

/// One page's results and Tenor's next position.
pub(crate) fn page(provider: Provider, body: &Value) -> (Vec<Value>, Option<String>) {
    match provider {
        Provider::Tenor => (
            body["results"].as_array().cloned().unwrap_or_default(),
            body["next"].as_str().map(str::to_owned),
        ),
        Provider::Giphy => (body["data"].as_array().cloned().unwrap_or_default(), None),
    }
}

/// The results kept (by id, first seen first, at most `limit`) as Discord GIFs.
pub(crate) fn results(provider: Provider, items: &[Value], limit: usize) -> Value {
    let mut seen = std::collections::HashSet::new();
    let gifs: Vec<Value> = items
        .iter()
        .filter(|item| {
            item["id"]
                .as_str()
                .is_some_and(|id| seen.insert(id.to_owned()))
        })
        .take(limit)
        .filter_map(|item| match provider {
            Provider::Tenor => tenor_gif(item),
            Provider::Giphy => giphy_gif(item),
        })
        .collect();
    Value::Array(gifs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_take_discord_shapes() {
        let tenor = json!({"id": "1", "title": "", "h1_title": "Hi", "itemurl": "https://tenor.com/view/1",
            "media": [{"gif": {"url": "https://g/1.gif"}, "tinywebm": {"url": "https://g/1.webm", "dims": [220, 120], "preview": "https://g/1.png"}}]});
        let gif = tenor_gif(&tenor).unwrap();
        assert_eq!(gif["title"], "Hi");
        assert_eq!(gif["width"], 220);
        let giphy = json!({"id": "a", "title": "t", "url": "https://giphy.com/gifs/a",
            "images": {"original": {"url": "https://m/a.gif"}, "fixed_height": {"mp4": "https://m/a.mp4", "width": "200", "height": "100"}}});
        assert_eq!(giphy_gif(&giphy).unwrap()["height"], 100.0);
        let cats = categories(
            Provider::Tenor,
            &json!({"tags": [{"searchterm": "yes", "image": "https://c/y.gif"}]}),
        );
        assert_eq!(cats["categories"][0]["name"], "yes");
        assert_eq!(cats["gifs"][0]["src"], "https://c/y.gif");
        assert!(categories(Provider::Giphy, &json!({"data": []})).is_null());
        assert_eq!(
            address(Provider::Tenor, &Ask::Search("a b".into()), 50, "", 0).unwrap(),
            "https://api.tenor.com/v1/search?key=3Z0688EVWYKH&locale=en_us&q=a+b&limit=50"
        );
        assert!(
            address(
                Provider::Giphy,
                &Ask::Share {
                    id: "a".into(),
                    query: String::new()
                },
                0,
                "",
                0
            )
            .is_none()
        );
        assert_eq!(
            results(Provider::Tenor, &[tenor.clone(), tenor], 50)
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn provider_src_prefers_compact_webp_or_gif_and_never_emits_webm() {
        let tenor_webp = json!({
            "id": "10",
            "title": "wave",
            "itemurl": "https://tenor.com/view/10",
            "media": [{
                "gif": {"url": "https://media.tenor.com/x/full.gif", "dims": [498, 280]},
                "tinywebm": {"url": "https://media.tenor.com/x/tiny.webm", "dims": [220, 124]},
                "tinywebp": {"url": "https://media.tenor.com/x/tiny.webp", "dims": [220, 124], "preview": "https://media.tenor.com/x/p.png"},
                "tinygif": {"url": "https://media.tenor.com/x/tiny.gif", "dims": [220, 124]}
            }]
        });
        let out = tenor_gif(&tenor_webp).unwrap();
        assert_eq!(out["src"], "https://media.tenor.com/x/tiny.webp");
        assert_eq!(out["gif_src"], "https://media.tenor.com/x/full.gif");

        let tenor_tinygif = json!({
            "id": "11",
            "itemurl": "https://tenor.com/view/11",
            "media": [{
                "gif": {"url": "https://media.tenor.com/y/full.gif"},
                "tinywebm": {"url": "https://media.tenor.com/y/tiny.webm", "dims": [200, 100]},
                "tinygif": {"url": "https://media.tenor.com/y/tiny.gif", "dims": [200, 100]},
                "nanogif": {"url": "https://media.tenor.com/y/nano.gif", "dims": [90, 45]}
            }]
        });
        let out = tenor_gif(&tenor_tinygif).unwrap();
        assert_eq!(out["src"], "https://media.tenor.com/y/tiny.gif");
        assert_eq!(out["gif_src"], "https://media.tenor.com/y/full.gif");

        let tenor_nanogif = json!({
            "id": "12",
            "itemurl": "https://tenor.com/view/12",
            "media": [{
                "gif": {"url": "https://media.tenor.com/z/full.gif"},
                "tinywebm": {"url": "https://media.tenor.com/z/tiny.webm", "dims": [200, 100]},
                "nanogif": {"url": "https://media.tenor.com/z/nano.gif", "dims": [120, 60]}
            }]
        });
        let out = tenor_gif(&tenor_nanogif).unwrap();
        assert_eq!(out["src"], "https://media.tenor.com/z/nano.gif");

        // When only `gif` and `tinywebm` are present, fall back to `gif` instead of leaking `.webm`.
        let tenor_webm_fallback = json!({
            "id": "13",
            "itemurl": "https://tenor.com/view/13",
            "media": [{
                "gif": {"url": "https://media.tenor.com/w/full.gif"},
                "tinywebm": {"url": "https://media.tenor.com/w/tiny.webm", "dims": [220, 120]}
            }]
        });
        let out = tenor_gif(&tenor_webm_fallback).unwrap();
        assert_eq!(out["src"], "https://media.tenor.com/w/full.gif");
        assert!(!out["src"].as_str().unwrap().ends_with(".webm"));

        let giphy_webp = json!({
            "id": "g1",
            "title": "cat",
            "url": "https://giphy.com/gifs/g1",
            "images": {
                "original": {"url": "https://media.giphy.com/media/g1/giphy.gif", "width": "480", "height": "270"},
                "fixed_width": {"webp": "https://media.giphy.com/media/g1/200w.webp", "url": "https://media.giphy.com/media/g1/200w.gif", "width": "200", "height": "113"},
                "fixed_height": {"mp4": "https://media.giphy.com/media/g1/200.mp4", "width": "356", "height": "200"}
            }
        });
        let out = giphy_gif(&giphy_webp).unwrap();
        assert_eq!(out["src"], "https://media.giphy.com/media/g1/200w.webp");
        assert_eq!(out["gif_src"], "https://media.giphy.com/media/g1/giphy.gif");
        assert_eq!(out["width"], 200.0);
        assert_eq!(out["height"], 113.0);
    }
}
