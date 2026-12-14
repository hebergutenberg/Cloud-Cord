//! Message search: the header field, its Filters popout, and the results panel, measured in
//! `design/dom/popouts/search-focus-darker-cozy.json` and `channel/search-results-darker-cozy.json`, requests as
//! `TRAFFIC/search.json` records: `GET /guilds/{id}/messages/search?content=…&sort_by=timestamp&sort_order=desc
//! &offset=0` (or `/channels/{id}/messages/search` in a DM). The panel (`searchResultsWrap_QHVbp3`, 418 wide) groups
//! results by channel, highlights the searched words, and opens a result in its channel on click. The filter rows put
//! their operator into the field; `from:`, `mentions:`, `in:` and `has:` are sent as their query parameters.

use super::{Root, avatar_source, color, editor_style, icon};
use crate::editor::{Editor, EditorEvent};
use crate::net::Request;
use dc_state::{Id, Message};
use gpui::{
    AnyElement, App, Context, Entity, FontWeight, IntoElement, SharedString, StyledText,
    Subscription, TextRun, Window, deferred, div, img, prelude::*, px,
};

mod inline;
mod prefill;
pub(crate) mod tokens;

pub(super) const RESULTS_KEY: &str = "search-results";
/// `rgba(253, 184, 51, 0.3)` behind matched words in the capture.
pub(super) const HIGHLIGHT: u32 = 0xfdb8334d;

fn first_http_url(content: &str) -> Option<String> {
    content.split_whitespace().find_map(|token| {
        let trimmed = token.trim_start_matches(['(', '[', '<', '"', '\'']);
        let stripped = trimmed.trim_end_matches(['.', ',', ')', '!', '?', ']', '>', '"', '\'']);
        (stripped.starts_with("http://") || stripped.starts_with("https://"))
            .then(|| stripped.to_owned())
    })
}

/// Module 252715 / `BBH`: search result sort modes (`sort-by-option-*`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SortMode {
    #[default]
    Newest,
    Oldest,
    MostRelevant,
}

pub(crate) struct Search {
    pub field: Entity<Editor>,
    _events: Subscription,
    pub focused: bool,
    selected_option: usize,
    scope: (Option<Id>, Option<Id>),
    request_generation: u64,
    _focus_events: Vec<Subscription>,
    /// The query the panel shows results for.
    pub shown: Option<String>,
    /// Last shown query retained while the search panel plays its close animation.
    pub last_shown: Option<String>,
    pub sort: SortMode,
    pub sort_open: bool,
    /// The method and route of the last search request, for the harness.
    pub last_route: Option<String>,
    /// The offset of the page shown (`getSearchResultsOffset`): 25 times the page index.
    pub offset: u64,
    /// While a page of the same query and sort loads, the count of the answer before it (module 477654 keeps it
    /// under `searchResultsPaginationKey`, `{mode}:{query}`), so the pager stays.
    pub carried_total: Option<u64>,
    /// The page number field a gap of the pager opened.
    pub jump: Option<super::search_pager::Jump>,
    /// The results scroller, back at the top for each page.
    pub scroll: gpui::ScrollHandle,
    /// SearchQueryStore `showBlockedResults`: the results of blocked and ignored people are shown too.
    pub show_blocked: bool,
}

/// Builds the `sort_by`, `sort_order`, and `offset` query parameters for the selected [`SortMode`].
pub(super) fn sort_query_params(sort: SortMode, offset: u64) -> Vec<String> {
    match sort {
        SortMode::MostRelevant => vec![
            "sort_by=relevance".to_owned(),
            "sort_order=desc".to_owned(),
            format!("offset={offset}"),
        ],
        SortMode::Newest | SortMode::Oldest => {
            // Not in the pinned client: SearchFix past offset 5000 (`plugin_hooks/search_fix.rs`).
            let (sent_oldest_first, sent_offset) =
                super::plugin_hooks::search_fix(sort == SortMode::Oldest, offset);
            vec![
                "sort_by=timestamp".to_owned(),
                format!(
                    "sort_order={}",
                    if sent_oldest_first { "asc" } else { "desc" }
                ),
                format!("offset={sent_offset}"),
            ]
        }
    }
}

/// The line under the results that hides or shows those of blocked and ignored people (module 36544): what is hidden
/// while they are, and what to hide while they are shown.
/// Byte ranges of `text` where any of `needles` occurs, compared lower-cased, sorted and merged. Lower-casing can
/// change a character's byte length (Turkish `İ` grows from 2 to 3 bytes, the Kelvin sign `K` shrinks from 3 to 1),
/// so offsets found in `text.to_lowercase()` are not offsets of `text`. The search runs on a lower-cased copy that
/// remembers, for each of its bytes, the character of `text` it came from: every range starts and ends on one of
/// `text`'s character boundaries, as a text run needs.
pub(super) fn match_ranges(text: &str, needles: &[&str]) -> Vec<std::ops::Range<usize>> {
    let mut lower = String::with_capacity(text.len());
    let mut origin: Vec<std::ops::Range<usize>> = Vec::with_capacity(text.len());
    for (at, character) in text.char_indices() {
        let span = at..at + character.len_utf8();
        for low in character.to_lowercase() {
            lower.push(low);
            origin.extend(std::iter::repeat_n(span.clone(), low.len_utf8()));
        }
    }
    let mut found: Vec<std::ops::Range<usize>> = Vec::new();
    for needle in needles {
        let needle = needle.to_lowercase();
        if needle.is_empty() {
            continue;
        }
        for (start, matched) in lower.match_indices(needle.as_str()) {
            found.push(origin[start].start..origin[start + matched.len() - 1].end);
        }
    }
    found.sort_by_key(|range| range.start);
    let mut merged: Vec<std::ops::Range<usize>> = Vec::with_capacity(found.len());
    for range in found {
        match merged.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => merged.push(range),
        }
    }
    merged
}

pub(super) fn blocked_results_text(blocked: u64, ignored: u64, shown: bool) -> String {
    let both = blocked + ignored;
    match (shown, blocked > 0, ignored > 0) {
        (true, true, true) => dc_intl::t!("OvJs9w", count = both),
        (true, true, false) => dc_intl::t!("n/1QFS", count = blocked),
        (true, false, _) => dc_intl::t!("ypezTA", count = ignored),
        (false, true, true) => dc_intl::t!("EJHRcV", count = both),
        (false, true, false) => dc_intl::t!("HTE8JP", count = blocked),
        (false, false, _) => dc_intl::t!("e7f8r9", count = ignored),
    }
}

/// The count of an answer, either search's.
pub(super) fn total_of(fetched: &serde_json::Value) -> Option<u64> {
    results_body(fetched)["total_results"].as_u64()
}

/// The words of the query outside operators, which the results highlight.
pub(crate) fn plain_words(query: &str) -> Vec<String> {
    operators(query)
        .1
        .split_whitespace()
        .map(str::to_lowercase)
        .collect()
}

/// The words of a query, with a quoted `in:` value (a thread or a group named with spaces) kept as one word.
fn split_words(query: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut rest = query.trim_start();
    while !rest.is_empty() {
        let mut len = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let mut word = rest[..len].to_owned();
        if let Some(value) = rest.strip_prefix("in:") {
            let after = value.trim_start();
            if let Some(end) = tokens::quoted_end(after) {
                word = format!("in:{}", &after[..end]);
                len = rest.len() - after.len() + end;
            }
        }
        words.push(word);
        rest = rest[len..].trim_start();
    }
    words
}

/// `from:name in:channel has:link mentions:name` and the rest as `content`.
pub(crate) fn operators(query: &str) -> (Vec<(&'static str, String)>, String) {
    let mut found = Vec::new();
    let mut content = Vec::new();
    let mut words = split_words(query).into_iter().peekable();
    while let Some(word) = words.next() {
        let joined;
        let word = if matches!(word.as_str(), "from:" | "mentions:" | "in:" | "has:")
            && words.peek().is_some_and(|next| !next.contains(':'))
        {
            joined = format!("{word}{}", words.next().unwrap());
            joined.as_str()
        } else {
            word.as_str()
        };
        match word.split_once(':') {
            Some(("from", value)) if !value.is_empty() => found.push(("from", value.to_owned())),
            Some(("mentions", value)) if !value.is_empty() => {
                found.push(("mentions", value.to_owned()))
            }
            Some(("in", value)) if !value.is_empty() => {
                let value = value.trim_start_matches('#');
                let value = if value.starts_with('"') {
                    tokens::unquote(value)
                } else {
                    value.to_owned()
                };
                found.push(("in", value))
            }
            Some(("has", value)) if !value.is_empty() => found.push(("has", value.to_owned())),
            Some((key, value)) if !value.is_empty() => match key.to_lowercase().as_str() {
                "authortype" => found.push(("author_type", value.to_lowercase())),
                "pinned" => found.push(("pinned", value.to_lowercase())),
                "before" => found.push(("before", value.to_owned())),
                "after" => found.push(("after", value.to_owned())),
                "during" => found.push(("during", value.to_owned())),
                // Not in the pinned client: BetterSearch's filters (`plugin_hooks/better_search.rs`).
                _ => match super::plugin_hooks::better_search_filter(key, value) {
                    Some(filter) => found.push(filter),
                    None => content.push(word.to_owned()),
                },
            },
            _ => content.push(word.to_owned()),
        }
    }
    (found, content.join(" "))
}

/// "By default, searching in DMs..." (`isCrossDmSearchEnabled`, settings proto `text_and_images.is_cross_dm_search_enabled`,
/// off by default): its second option searches across all DMs.
const CROSS_DM_SEARCH: &str = "message_search_default_dm_search_behavior";
/// `tc619d`.
const ALL_DMS_SUBTITLE: &str = "in all Direct Messages";
/// `SEARCH_TABS_DMS`.
const DMS_TABS_ROUTE: &str = "/users/@me/messages/search/tabs";
/// `getLimit` of the DM search (module 753806).
const TABS_LIMIT: u64 = 25;

/// `SearchFetchManager.createRequestPayload` (module 956467) for the messages tab: the query's fields under
/// `tabs.messages` with the sort, the offset and the limit, `track_exact_total_hits` set. Parsed queries (module 822382
/// `Zf`) hold `content` as one string, `pinned` as one boolean, `min_id`/`max_id` as ids, and every other field as a
/// list.
fn tabs_payload(params: &[String]) -> serde_json::Value {
    use serde_json::{Map, Value, json};
    let mut tab = Map::new();
    let mut content = Vec::new();
    for param in params {
        let Some((key, value)) = param.split_once('=') else {
            continue;
        };
        let value = decode(value);
        match key {
            "content" => content.push(value),
            "sort_by" | "sort_order" | "min_id" | "max_id" => {
                tab.insert(key.to_owned(), Value::String(value));
            }
            "offset" => {
                tab.insert(key.to_owned(), json!(value.parse::<u64>().unwrap_or(0)));
            }
            "pinned" => {
                tab.insert(key.to_owned(), Value::Bool(value == "true"));
            }
            _ => {
                let list = tab
                    .entry(key.to_owned())
                    .or_insert_with(|| Value::Array(Vec::new()));
                if let Value::Array(list) = list {
                    list.push(Value::String(value));
                }
            }
        }
    }
    let content = content.join(" ").trim().to_owned();
    if !content.is_empty() {
        tab.insert("content".to_owned(), Value::String(content));
    }
    tab.insert("limit".to_owned(), json!(TABS_LIMIT));
    json!({"tabs": {"messages": tab}, "track_exact_total_hits": true})
}

/// The reverse of `encode`.
fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && let Some(byte) = text
                .get(index + 1..index + 3)
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
        {
            out.push(byte);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The results of either search: a GET's body, or the messages tab of the tabs search's answer (`body.tabs.messages`,
/// which carries `total_results`, `messages`, `threads` as the GET's body does).
pub(super) fn results_body(fetched: &serde_json::Value) -> &serde_json::Value {
    let body = if fetched.get("ok").is_some() && fetched.get("status").is_some() {
        &fetched["body"]
    } else {
        fetched
    };
    match body.get("tabs") {
        Some(tabs) => &tabs["messages"],
        None => body,
    }
}

pub(super) fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

impl Root {
    /// The search context of module 775427 `J`: in a DM it is `{type: DMS}` (every DM) when the setting is on, else the
    /// DM itself.
    pub(super) fn search_all_dms(&self) -> bool {
        self.guild.is_none()
            && self.current_dm().is_some()
            && self.pref_index(CROSS_DM_SEARCH, 0) == 1
    }

    /// Capture only: `search last` names the last request; `search answer <total>` answers it as the server would
    /// (no messages), in the shape of the route it went to; `search state` reads the field, the query of the last
    /// search, the number of searches sent and whether the filters popout is open.
    #[cfg(feature = "capture")]
    pub(crate) fn script_search(&mut self, words: &[&str], cx: &App) -> String {
        match words {
            ["state"] => self.search.as_ref().map_or_else(
                || "no search".to_owned(),
                |search| {
                    let field = search.field.read(cx);
                    format!(
                        "field={:?} caret={:?} searched={:?} requests={} popout={}",
                        field.text(),
                        field.collapsed_caret(),
                        search.shown,
                        search.request_generation,
                        search.focused,
                    )
                },
            ),
            ["last"] => self
                .search
                .as_ref()
                .and_then(|search| search.last_route.clone())
                .unwrap_or_else(|| "no search".to_owned()),
            ["answer", total] => {
                let total = total.parse::<u64>().unwrap_or(0);
                let tabs = self
                    .search
                    .as_ref()
                    .and_then(|search| search.last_route.as_deref())
                    .is_some_and(|route| route.starts_with("POST"));
                let body = serde_json::json!({"total_results": total, "messages": []});
                let answer = if tabs {
                    serde_json::json!({"ok": true, "status": 200, "body": {"tabs": {"messages": body}}})
                } else {
                    body
                };
                self.fetched.insert(RESULTS_KEY.to_owned(), answer);
                format!("answered with {total}")
            }
            _ => "usage: search last | search answer <total> | search state".to_owned(),
        }
    }

    fn ensure_search(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<Editor> {
        if let Some(search) = self.search.as_ref() {
            return search.field.clone();
        }
        let field = cx.new(|cx| {
            let mut style = editor_style();
            style.size = 14.;
            style.line_height = 22.;
            style.font.weight = FontWeight(500.);
            style.placeholder = "--input-placeholder-text-default".into();
            let mut field = Editor::new(style, cx);
            field.set_ellipsis_placeholder(true);
            field.set_reports_all_edits(true);
            field.set_single_line(true);
            // Enter leaves the query as typed, trailing space included (module 586944 `K` never edits it).
            field.set_keeps_text(true);
            field.set_token_fallback(tokens::lenient);
            field
        });
        let events = cx.subscribe(&field, |this, editor, event: &EditorEvent, cx| {
            match event {
                // Module 586944 `K`: the search runs and `B` closes the filters popout, but the field keeps the
                // focus, so the query can be edited and searched again.
                EditorEvent::Submit(_) => {
                    let query = editor.read(cx).text().trim().to_owned();
                    this.run_search(query, cx);
                }
                EditorEvent::Cancel => this.clear_search(cx),
                EditorEvent::Edited => {
                    this.refresh_search_tokens(&editor, cx);
                    if let Some(search) = this.search.as_mut() {
                        search.focused = true;
                        search.selected_option = 0;
                    }
                }
            }
            cx.notify();
        });
        let handle = gpui::Focusable::focus_handle(field.read(cx), cx);
        let focus = cx.on_focus(&handle, window, |this, _, cx| {
            if let Some(search) = this.search.as_mut() {
                search.focused = true;
            }
            cx.notify();
        });
        let blur = cx.on_blur(&handle, window, |this, _, cx| {
            if let Some(search) = this.search.as_mut() {
                search.focused = false;
            }
            cx.notify();
        });
        self.search = Some(Search {
            selected_option: 0,
            scope: self.header_search_scope(),
            request_generation: 0,
            _focus_events: vec![focus, blur],
            field: field.clone(),
            _events: events,
            focused: false,
            shown: None,
            last_shown: None,
            sort: SortMode::default(),
            sort_open: false,
            last_route: None,
            offset: 0,
            carried_total: None,
            jump: None,
            scroll: gpui::ScrollHandle::new(),
            show_blocked: false,
        });
        field
    }

    fn header_search_scope(&self) -> (Option<Id>, Option<Id>) {
        (
            self.guild,
            self.guild.is_none().then_some(self.channel).flatten(),
        )
    }

    pub(super) fn search_response_key(&self, key: String) -> Option<String> {
        let Some(generation) = key.strip_prefix("search-results:") else {
            return Some(key);
        };
        let search = self.search.as_ref()?;
        (generation.parse() == Ok(search.request_generation)
            && search.shown.is_some()
            && search.scope == self.header_search_scope())
        .then(|| RESULTS_KEY.to_owned())
    }

    pub(super) fn search_placeholder(&self) -> String {
        // Module 586944: "Search <name>" for the channel searched, a DM by its person's tag (`E3` of module 822382,
        // `getUserTag`) and a group DM by its name; "Search in DMs" is the search of all DMs.
        if let Some(channel) = self.current_dm() {
            let name = if channel.kind == 1 {
                channel
                    .recipients
                    .first()
                    .and_then(|id| self.stores.users.get(id))
                    .map(|user| match user.discriminator.as_str() {
                        "" | "0" => user.username.clone(),
                        legacy => format!("{}#{legacy}", user.username),
                    })
            } else {
                Some(self.private_channel_name(channel))
            };
            match name {
                Some(name) => dc_intl::t!("LDZtFO", name = name.as_str()).to_owned(),
                None => dc_intl::t!("m7OrlR").to_owned(),
            }
        } else {
            dc_intl::t!(
                "LDZtFO",
                name = self.current_guild().map_or("", |guild| guild.name.as_str())
            )
        }
    }

    pub(super) fn search_field(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Editor> {
        let field = self.ensure_search(window, cx);
        let scope = self.header_search_scope();
        if self
            .search
            .as_ref()
            .is_some_and(|search| search.scope != scope)
        {
            self.clear_search(cx);
            self.search.as_mut().unwrap().scope = scope;
        }
        let placeholder = self.search_placeholder();
        field.update(cx, |editor, _| editor.set_placeholder(placeholder));
        self.refresh_search_tokens(&field, cx);
        field
    }

    pub(super) fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let field = self.ensure_search(window, cx);
        window.focus(&gpui::Focusable::focus_handle(field.read(cx), cx), cx);
        if let Some(search) = self.search.as_mut() {
            search.focused = true;
        }
        cx.notify();
    }

    pub(super) fn search_field_focused(&self, window: &Window, cx: &App) -> bool {
        self.search.as_ref().is_some_and(|search| {
            gpui::Focusable::focus_handle(search.field.read(cx), cx).is_focused(window)
        })
    }

    /// Escape in the message search field (module 586944 `X`). A typed query is cleared and the filters popout opens
    /// (`Y(""), I(!0)`), the field keeping the focus. An empty one takes the focus off the field (`q`); its blur (`B`)
    /// finds no query and cleans the search up, which closes the results.
    pub(super) fn search_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(search) = self.search.as_mut() else {
            return;
        };
        if search.field.read(cx).text().is_empty() {
            self.clear_search(cx);
            window.focus(&self.focus, cx);
        } else {
            search.field.update(cx, |field, cx| {
                field.set_text("");
                cx.notify();
            });
            search.focused = true;
            search.selected_option = 0;
        }
        cx.notify();
    }

    pub(super) fn clear_search(&mut self, cx: &mut Context<Self>) {
        if let Some(search) = self.search.as_mut() {
            search.field.update(cx, |editor, _| editor.set_text(""));
            search.shown = None;
            search.focused = false;
            search.sort_open = false;
            // `cleanUpSearchState`: the choice to show blocked results goes with the search.
            search.show_blocked = false;
        }
        cx.notify();
    }

    pub(super) fn run_search(&mut self, query: String, cx: &mut Context<Self>) {
        self.run_search_at(query, 0, cx);
    }

    /// A search for one page of results: `offset` is 25 times the page index.
    pub(super) fn run_search_at(&mut self, query: String, offset: u64, cx: &mut Context<Self>) {
        if query.trim().is_empty() {
            return;
        }
        // `searchResultsPaginationKey`: the same query in the same sort keeps the count while the page loads.
        let carried = self.search.as_ref().and_then(|search| {
            (search.shown.as_deref() == Some(query.as_str()))
                .then(|| {
                    self.fetched
                        .get(RESULTS_KEY)
                        .and_then(total_of)
                        .or(search.carried_total)
                })
                .flatten()
        });
        let (found, content) = operators(&query);
        let mut params: Vec<String> = Vec::new();
        let mut channels = Vec::new();
        if !content.is_empty() {
            params.push(format!("content={}", encode(&content)));
        }
        for (name, value) in found {
            let lower = value.to_lowercase();
            match name {
                "from" | "mentions" => {
                    if let Some(user) = self.search_user_id(&value) {
                        let key = if name == "from" {
                            "author_id"
                        } else {
                            "mentions"
                        };
                        params.push(format!("{key}={user}"));
                    } else {
                        return;
                    }
                }
                "in" => {
                    if let Some(channel) = self.search_channel_id(&value) {
                        channels.push(channel);
                        params.push(format!("channel_id={channel}"));
                    } else {
                        return;
                    }
                }
                "author_type" => params.push(format!("author_type={}", encode(&lower))),
                "pinned" => params.push(format!("pinned={}", encode(&lower))),
                "before" | "after" | "during" => {
                    let kind = match name {
                        "before" => super::search_filters::DateKind::Before,
                        "after" => super::search_filters::DateKind::After,
                        _ => super::search_filters::DateKind::During,
                    };
                    if let Some(date) = super::search_filters::parse_date(&value) {
                        let (min, max) =
                            super::search_filters::date_bounds(&chrono::Local, kind, date);
                        if let Some(min) = min {
                            params.push(format!("min_id={min}"));
                        }
                        if let Some(max) = max {
                            params.push(format!("max_id={max}"));
                        }
                    }
                }
                "has" if lower == "forward" => params.push("has=snapshot".to_owned()),
                // Not in the pinned client: BetterSearch's query keys (`plugin_hooks/better_search.rs`).
                name if super::plugin_hooks::better_search_key(name) => {
                    params.push(format!("{name}={}", encode(&value)))
                }
                _ => params.push(format!("has={}", encode(&lower))),
            }
        }
        let sort_mode = self
            .search
            .as_ref()
            .map_or(SortMode::Newest, |search| search.sort);
        params.extend(sort_query_params(sort_mode, offset));
        self.fetched.remove(RESULTS_KEY);
        let all_dms = self.search_all_dms()
            && !(channels.len() == 1 && self.channel == channels.first().copied());
        let Some(search) = self.search.as_mut() else {
            return;
        };
        search.request_generation += 1;
        let request_key = format!("{RESULTS_KEY}:{}", search.request_generation);
        search.offset = offset;
        search.carried_total = carried;
        search.jump = None;
        search.scroll.set_offset(gpui::point(px(0.), px(0.)));
        search.last_route = Some(if all_dms {
            format!("POST {DMS_TABS_ROUTE}")
        } else {
            match (self.guild, self.channel) {
                (Some(guild), _) => format!("GET /guilds/{guild}/messages/search"),
                (None, Some(channel)) => format!("GET /channels/{channel}/messages/search"),
                _ => String::new(),
            }
        });
        if all_dms {
            // `{type: DMS}` has no GET route: the tabs search (`SearchTabFetcher`, module 177068) posts the query.
            let _ = self.requests.send(Request::Rest {
                key: Some(request_key),
                method: reqwest::Method::POST,
                route: DMS_TABS_ROUTE.to_owned(),
                body: Some(tabs_payload(&params)),
            });
        } else {
            let route = match (self.guild, self.channel) {
                (Some(guild), _) => {
                    format!("/guilds/{guild}/messages/search?{}", params.join("&"))
                }
                (None, Some(channel)) => {
                    format!("/channels/{channel}/messages/search?{}", params.join("&"))
                }
                _ => return,
            };
            let _ = self.requests.send(Request::Fetch {
                key: request_key,
                route,
            });
        }
        search.shown = Some(query.clone());
        search.last_shown = Some(query);
        search.focused = false;
        cx.notify();
    }

    /// The Filters popout under the focused, empty field: each row puts its operator into the field.
    pub(super) fn search_popout(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let search = self.search.as_ref()?;
        let focused = gpui::Focusable::focus_handle(search.field.read(cx), cx).is_focused(window);
        if !focused || !search.focused {
            return None;
        }
        let anchor = self.tip_anchors.borrow().get("header-search").copied()?;
        let inline = self.inline_search_rows(cx);
        let row = |name: &'static str,
                   title: &'static str,
                   operator: &'static str,
                   hint: &'static str| {
            div()
                .id(SharedString::from(format!("search-filter-{name}")))
                .h(px(44.))
                .px(px(8.))
                .py(px(4.))
                .rounded(px(8.))
                .cursor_pointer()
                .flex()
                .items_center()
                .hover(|style| style.bg(color("--interactive-background-hover")))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if operator.is_empty() {
                        this.open_search_filters(window, cx);
                        return;
                    }
                    if let Some(search) = this.search.as_ref() {
                        search.field.update(cx, |editor, cx| {
                            inline::insert_operator(editor, operator, cx)
                        });
                    }
                    this.focus_search(window, cx);
                }))
                .child(icon(name, 20., "--text-muted"))
                .child(
                    div()
                        .ml(px(8.))
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(px(14.))
                                .line_height(px(18.))
                                .font_weight(FontWeight(500.))
                                .text_color(color("--text-strong"))
                                .child(dc_intl::tr(title)),
                        )
                        .child(
                            div()
                                .flex()
                                .gap(px(4.))
                                .text_size(px(14.))
                                .line_height(px(18.))
                                .when(!operator.is_empty(), |this| {
                                    this.child(
                                        div()
                                            .font_weight(FontWeight(600.))
                                            .text_color(color("--text-subtle"))
                                            .child(operator),
                                    )
                                })
                                .child(
                                    div()
                                        .font_weight(FontWeight(500.))
                                        .text_color(color("--text-muted"))
                                        .child(dc_intl::tr(hint)),
                                ),
                        ),
                )
        };
        Some(
            deferred(
                div()
                    .absolute()
                    .left((anchor.right() - px(360.)).max(px(8.)))
                    .top(anchor.bottom() + px(8.))
                    .child(
                        div()
                            .id("search-popout")
                            .occlude()
                            .w(px(356_f32.min((self.viewport.0 - 16.).max(260.))))
                            .pt(px(12.))
                            .pb(px(12.))
                            .px(px(8.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(color("--border-subtle"))
                            .bg(color("--background-surface-high"))
                            .shadow(vec![super::shadow_high()])
                            .on_mouse_down_out(cx.listener(
                                |this, event: &gpui::MouseDownEvent, window, cx| {
                                    let in_input = this
                                        .tip_anchors
                                        .borrow()
                                        .get("header-search")
                                        .is_some_and(|b| b.contains(&event.position));
                                    if !in_input {
                                        window.focus(&this.focus, cx);
                                        cx.notify();
                                    }
                                },
                            ))
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .children(inline)
                            .when(self.active_search_filter(cx).is_none(), |menu| {
                                menu.child(
                                    div()
                                        .h(px(24.))
                                        .px(px(8.))
                                        .py(px(4.))
                                        .text_size(px(12.))
                                        .line_height(px(16.))
                                        .font_weight(FontWeight(600.))
                                        .text_color(color("--text-subtle"))
                                        .child(dc_intl::tr("Filters")),
                                )
                                .child(row("search_from", "From a specific user", "from:", "user"))
                                .child(row(
                                    "search_in",
                                    "Sent in a specific channel",
                                    "in:",
                                    "channel",
                                ))
                                .child(row(
                                    "search_has",
                                    "Includes a specific type of data",
                                    "has:",
                                    "link, embed or file",
                                ))
                                .child(row(
                                    "search_mentions",
                                    "Mentions a specific user",
                                    "mentions:",
                                    "user",
                                ))
                                .child(row(
                                    "search_more",
                                    "More filters",
                                    "",
                                    "dates, author type, and more",
                                ))
                                // Not in the pinned client: BetterSearch's filters (`icon: () => null`, `label: null`).
                                .children(
                                    super::plugin_hooks::better_search_keys().into_iter().map(
                                        |key| {
                                            div()
                                                .id(SharedString::from(format!(
                                                    "search-filter-{key}"
                                                )))
                                                .h(px(32.))
                                                .px(px(8.))
                                                .rounded(px(8.))
                                                .cursor_pointer()
                                                .flex()
                                                .items_center()
                                                .text_size(px(14.))
                                                .font_weight(FontWeight(500.))
                                                .text_color(color("--text-strong"))
                                                .hover(|style| {
                                                    style
                                                        .bg(color("--interactive-background-hover"))
                                                })
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        if let Some(search) = this.search.as_ref() {
                                                            search.field.update(
                                                                cx,
                                                                |editor, cx| {
                                                                    inline::insert_operator(
                                                                        editor,
                                                                        &format!("{key}:"),
                                                                        cx,
                                                                    )
                                                                },
                                                            );
                                                        }
                                                        this.focus_search(window, cx);
                                                    },
                                                ))
                                                .child(format!("{key}:"))
                                        },
                                    ),
                                )
                            }),
                    ),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }

    /// A message's text with the searched words on the highlight colour.
    fn highlighted(&self, text: &str, words: &[String], size: f32, weight: f32) -> AnyElement {
        let needles: Vec<&str> = words.iter().map(String::as_str).collect();
        let mut base = gpui::font(super::SANS);
        base.weight = FontWeight(weight);
        let run = |len: usize, marked: bool| TextRun {
            len,
            font: base.clone(),
            color: color("--text-default").into(),
            background_color: marked.then(|| gpui::rgba(HIGHLIGHT).into()),
            underline: None,
            strikethrough: None,
        };
        let mut runs: Vec<TextRun> = Vec::new();
        let mut index = 0;
        for found in match_ranges(text, &needles) {
            if found.start > index {
                runs.push(run(found.start - index, false));
            }
            runs.push(run(found.len(), true));
            index = found.end;
        }
        if index < text.len() {
            runs.push(run(text.len() - index, false));
        }
        div()
            .text_size(px(size))
            .line_height(px(22.))
            .child(StyledText::new(text.to_owned()).with_runs(runs))
            .into_any_element()
    }

    fn search_system_line(&self, message: &Message, cx: &mut Context<Self>) -> Option<AnyElement> {
        if super::dm::is_system(message) {
            Some(self.system_message(message, cx))
        } else if super::automod_alert::is_raid_card(message) {
            Some(self.automod_raid_line(message, cx))
        } else if dc_state::message_kinds::presentation(message)
            == dc_state::message_kinds::Presentation::System
        {
            self.kind_line(message, cx)
        } else {
            None
        }
    }

    fn search_result_body(
        &self,
        message: &Message,
        card_index: usize,
        words: &[String],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // SearchResult (36544) uses the ordinary message component (636922),
        // including the system content from 117096. A join has no message text.
        if let Some(line) = self.search_system_line(message, cx) {
            return div()
                .min_h(px(48.))
                .py(px(8.))
                .child(line)
                .into_any_element();
        }
        let avatar = self
            .images
            .get(&self.guild_avatar_source(&message.author).0)
            .cloned();
        let avatar_trigger = self.message_author_trigger(
            format!("search-avatar-{}", message.id),
            message,
            div()
                .size(px(40.))
                .rounded_full()
                .overflow_hidden()
                .children(avatar.map(|image| img(image).size(px(40.)).rounded_full())),
            cx,
        );
        let author_trigger = self.message_author_trigger(
            format!("search-author-{}", message.id),
            message,
            div()
                .line_height(px(22.))
                .font_weight(FontWeight(500.))
                .text_color(self.guild_author_color(message.author.id, "--text-strong"))
                .hover(|style| style.underline())
                .child(self.guild_display_name(&message.author)),
            cx,
        );
        let prev_media_width = self.media_width_override.replace(Some(295.));
        let prev_block_offset =
            self.block_offset_override
                .replace(crate::inline::scoped_block_offset(
                    crate::inline::SEARCH_BLOCK_OFFSET,
                    card_index,
                ));
        let prev_words = std::mem::replace(
            &mut *self.search_highlight_words.borrow_mut(),
            words.to_vec(),
        );
        let body = (!message.content.is_empty() && !self.hides_inline_media_content(message))
            .then(|| self.content_in(message, cx));
        let forwarded = self.forwarded_block(message, cx);
        let accessories = self.accessories(message, cx);
        *self.search_highlight_words.borrow_mut() = prev_words;
        self.block_offset_override.set(prev_block_offset);
        self.media_width_override.set(prev_media_width);
        div()
            .relative()
            // Empty text and unsupported media must still fit the full 40px avatar.
            .min_h(px(58.))
            .py(px(8.))
            .pl(px(72.))
            .pr(px(16.))
            .child(
                div()
                    .absolute()
                    .left(px(16.))
                    .top(px(10.))
                    .size(px(40.))
                    .child(avatar_trigger),
            )
            .child(
                div()
                    .h(px(22.))
                    .flex()
                    .items_center()
                    .child(author_trigger)
                    .child(
                        div()
                            .ml(px(4.))
                            .text_size(px(12.))
                            .font_weight(FontWeight(500.))
                            .text_color(color("--text-muted"))
                            .child(super::header_time(
                                message.local_time(),
                                chrono::Local::now(),
                            )),
                    ),
            )
            .children(body)
            .children(forwarded)
            .children(accessories)
            .into_any_element()
    }

    fn search_result(
        &self,
        message: &Message,
        card_index: usize,
        words: &[String],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let target = message.clone();
        let menu_target = message.clone();
        let group = SharedString::from(format!("search-card-{}", message.id));
        div()
            .id(SharedString::from(format!("search-result-{}", message.id)))
            .group(group.clone())
            .relative()
            // Module 36544 `handleContextMenu`: the result's own menu (module 847342).
            .on_mouse_up(
                gpui::MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseUpEvent, _, cx| {
                    cx.stop_propagation();
                    if this.menu_hit.is_none()
                        && this.chat_extra.game_mention_hit.is_none()
                        && this.chat_extra.mention_hit.is_none()
                        && this.chat_extra.attachment_hit.is_none()
                        && let Some(url) = first_http_url(&menu_target.content)
                    {
                        this.menu_hit = Some((
                            event.position,
                            super::menu::Hit::Link {
                                label: url.clone(),
                                url,
                            },
                        ));
                    }
                    this.open_search_result_menu(event.position, menu_target.clone(), cx);
                }),
            )
            .mb(px(8.))
            .rounded(px(8.))
            .border_1()
            .border_color(color("--border-subtle"))
            .bg(color("--background-surface-high"))
            .overflow_hidden()
            .hover(|style| style.bg(color("--background-surface-higher")))
            .child(self.search_result_body(message, card_index, words, cx))
            // `button_36544`: Jump button, top right while hovered, matching Pinned Messages.
            .child(
                div()
                    .absolute()
                    .top(px(8.))
                    .right(px(8.))
                    .invisible()
                    .group_hover(group, |style| style.visible())
                    .child(
                        div()
                            .id(SharedString::from(format!("search-jump-{}", message.id)))
                            .h(px(32.))
                            .px(px(11.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(color("--control-secondary-border-default"))
                            .bg(color("--control-secondary-background-default"))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .text_size(px(14.))
                            .line_height(px(18.))
                            .font_weight(FontWeight(500.))
                            .text_color(color("--control-secondary-text-default"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                // Module 36544: `k.A(e, n) && n()`, the check of module 81437 before the route changes.
                                if !this.jump_allowed(&target) {
                                    cx.notify();
                                    return;
                                }
                                this.jump_to_message_in(
                                    this.guild,
                                    target.channel_id,
                                    target.id,
                                    true,
                                    None,
                                );
                                cx.notify();
                            }))
                            .child(dc_intl::tr("Jump")),
                    ),
            )
            .into_any_element()
    }

    /// `resultsBlocked_3Zk3yP` (stylesheet 1b45d33a96dd1b9c): `--background-mod-normal` with a 1px
    /// `--background-base-lowest` border, 3px corners, 6px by 18px, 14px `--text-muted` (`--text-default` under the
    /// pointer), after the 32px `resultsBlockedImage_3Zk3yP` 20px before the text. A press shows or hides those results
    /// (`SEARCH_SET_SHOW_BLOCKED_RESULTS`) and the list scrolls to its end. The image (`abbc14555963e723.svg` in a dark
    /// theme) is not in the snapshot: its place is kept empty.
    fn blocked_results_line(
        &self,
        blocked: u64,
        ignored: u64,
        shown: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id("search-results-blocked")
            .flex()
            .items_center()
            .px(px(18.))
            .py(px(6.))
            .rounded(px(3.))
            .border_1()
            .border_color(color("--background-base-lowest"))
            .bg(color("--background-mod-normal"))
            .text_size(px(14.))
            .text_color(color("--text-muted"))
            .cursor_pointer()
            .hover(|style| style.text_color(color("--text-default")))
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(search) = this.search.as_mut() {
                    search.show_blocked = !search.show_blocked;
                    search.scroll.scroll_to_bottom();
                }
                cx.notify();
            }))
            .child(div().size(px(32.)).flex_none().mr(px(20.)))
            .child(blocked_results_text(blocked, ignored, shown))
            .into_any_element()
    }

    /// `searchResultsWrap_QHVbp3`: the count, Filters and Sort, then results grouped by channel.
    pub(super) fn search_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let search = self.search.as_ref()?;
        let closing =
            super::motion::side_panel::is_closing(super::motion::side_panel::Slot::Search);
        let query = search
            .shown
            .clone()
            .or_else(|| closing.then(|| search.last_shown.clone()).flatten())?;
        let words = plain_words(&query);
        let body = self.fetched.get(RESULTS_KEY).map(results_body);
        let total = body.and_then(|body| body["total_results"].as_u64());
        // `el` of module 252715: across all DMs the count gets "in all Direct Messages" under it (`tc619d`).
        // While searching (`er`) there is no subtitle.
        let subtitle = (search
            .last_route
            .as_deref()
            .is_some_and(|route| route.starts_with("POST"))
            && total.is_some())
        .then(|| dc_intl::tr(ALL_DMS_SUBTITLE));
        let threads: Vec<(Id, String, Id)> = body
            .and_then(|body| body["threads"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|thread| {
                Some((
                    thread["id"].as_str()?.parse().ok()?,
                    thread["name"].as_str()?.to_owned(),
                    thread["parent_id"].as_str()?.parse().ok()?,
                ))
            })
            .collect();
        let results: Vec<Message> = body
            .and_then(|body| body["messages"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|group| group.as_array().and_then(|group| group.first()))
            .filter_map(Message::from_value)
            .collect();
        // Module 956972: how many results are blocked (or else ignored), and module 36544 leaves them out until the
        // line under the results shows them.
        let (mut blocked, mut ignored) = (0u64, 0u64);
        let results: Vec<Message> = results
            .into_iter()
            .filter(|message| {
                let (is_blocked, is_ignored) = self.hidden_for_message(message);
                if is_blocked {
                    blocked += 1;
                } else if is_ignored {
                    ignored += 1;
                }
                search.show_blocked || !(is_blocked || is_ignored)
            })
            .collect();
        let guild = self.current_guild();
        let guild_id = guild.map(|g| g.id);
        enum GroupKind {
            GuildChannel,
            Thread,
            Dm,
            GroupDm,
        }
        let channel_name = |id: Id| -> (String, GroupKind, String) {
            if let Some((_, name, parent)) = threads.iter().find(|(thread, _, _)| *thread == id) {
                let parent_name = guild
                    .and_then(|guild| guild.channels.iter().find(|channel| channel.id == *parent))
                    .map(|channel| channel.name.clone())
                    .unwrap_or_default();
                return (name.clone(), GroupKind::Thread, parent_name);
            }
            if let Some(channel) =
                guild.and_then(|guild| guild.channels.iter().find(|channel| channel.id == id))
            {
                let category = channel
                    .parent_id
                    .and_then(|parent| {
                        guild.and_then(|guild| guild.channels.iter().find(|known| known.id == parent))
                    })
                    .map(|category| category.name.clone())
                    .unwrap_or_default();
                return (channel.name.clone(), GroupKind::GuildChannel, category);
            }
            if let Some(dm) = self
                .stores
                .private_channels
                .iter()
                .find(|dm| dm.id == id)
            {
                let name = self.private_channel_name(dm);
                let kind = if dm.kind == 3 {
                    GroupKind::GroupDm
                } else {
                    GroupKind::Dm
                };
                return (name, kind, String::new());
            }
            (String::new(), GroupKind::GuildChannel, String::new())
        };
        let mut groups: Vec<AnyElement> = Vec::new();
        let mut index = 0;
        while index < results.len() {
            let channel = results[index].channel_id;
            let mut end = index;
            while end < results.len() && results[end].channel_id == channel {
                end += 1;
            }
            let (name, kind, parent) = channel_name(channel);
            let is_thread = matches!(kind, GroupKind::Thread);
            let (lead_icon, is_dm) = match kind {
                GroupKind::Thread => ("search_thread", false),
                GroupKind::GuildChannel => ("text_channel", false),
                GroupKind::Dm => ("inbox_at", true),
                GroupKind::GroupDm => ("roles_group", true),
            };
            groups.push(
                div()
                    .mb(px(24.))
                    .child(
                        div()
                            .id(SharedString::from(format!("search-group-{channel}-{index}")))
                            .mb(px(8.))
                            .h(px(20.))
                            .cursor_pointer()
                            .hover(|style| style.underline())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if is_dm {
                                    this.select_home(Some(channel));
                                } else if let Some(gid) = guild_id {
                                    this.select(gid, Some(channel));
                                }
                                cx.notify();
                            }))
                            .flex()
                            .items_center()
                            .child(div().pr(px(4.)).child(icon(
                                lead_icon,
                                16.,
                                "--text-strong",
                            )))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .child(self.highlighted(&name, &words, 16., 500.)),
                            )
                            .when(!parent.is_empty(), |row| {
                                row.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .child(div().ml(px(4.)).pr(px(4.)).child(icon(
                                            if is_thread {
                                                "text_channel"
                                            } else {
                                                "search_category"
                                            },
                                            12.,
                                            "--text-default",
                                        )))
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .line_height(px(16.))
                                                .font_weight(FontWeight(500.))
                                                .text_color(color("--text-default"))
                                                .child(parent),
                                        ),
                                )
                            }),
                    )
                    .children(
                        results[index..end]
                            .iter()
                            .enumerate()
                            .map(|(offset, message)| {
                                self.search_result(message, index + offset, &words, cx)
                            }),
                    )
                    .into_any_element(),
            );
            index = end;
        }
        // Module 477654: the count the pager pages and whether page 400's warning stands.
        let pager_total = self.search_pager_total(total);
        let page_warning =
            total.is_some() && super::search_pager::limits(pager_total, search.offset).warning;
        let button = |id: &'static str, name: &'static str, label: &'static str| {
            div()
                .id(id)
                .h(px(32.))
                .px(px(11.))
                .rounded(px(8.))
                .border_1()
                .border_color(color("--control-secondary-border-default"))
                .bg(color("--control-secondary-background-default"))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(4.))
                .text_size(px(14.))
                .line_height(px(18.))
                .font_weight(FontWeight(500.))
                .text_color(color("--control-secondary-text-default"))
                .child(icon(name, 16., "--control-secondary-text-default"))
                .child(label)
        };
        let shown = query.clone();
        let empty = total == Some(0) && groups.is_empty() && blocked == 0 && ignored == 0;
        let sort_popout = self.search_sort_popout(shown, search, cx);
        Some(
            div()
                .flex_none()
                .w(px(419.))
                .h_full()
                .border_l_1()
                .border_color(color("--border-subtle"))
                .bg(color("--background-base-lowest"))
                .flex()
                .flex_col()
                .child(
                    div()
                        .map(|header| match subtitle {
                            // `searchHeaderWithSubtitle_DAJqRF`: at least 58px.
                            Some(_) => header.min_h(px(58.)),
                            None => header.h(px(49.)),
                        })
                        .px(px(16.))
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .line_height(px(20.))
                                .font_weight(FontWeight(500.))
                                .text_color(color("--text-strong"))
                                // `totalResultsWithSubtitle_DAJqRF`: a column, 2px above and below.
                                .when(subtitle.is_some(), |count| {
                                    count.flex().flex_col().py(px(2.))
                                })
                                .child(match total {
                                    Some(count) => dc_intl::format(
                                        "ZGVL3g",
                                        &[("count", dc_intl::Arg::Num(count as f64))],
                                    ),
                                    None => dc_intl::tr("Searching\u{2026}").to_owned(),
                                })
                                .children(subtitle.map(|subtitle| {
                                    // `body-xs/medium` in `--text-subtle`.
                                    div()
                                        .text_size(px(12.))
                                        .line_height(px(16.))
                                        .font_weight(FontWeight(500.))
                                        .text_color(color("--text-subtle"))
                                        .child(subtitle)
                                })),
                        )
                        .child(
                            div()
                                .flex()
                                .gap(px(8.))
                                .child(
                                    button(
                                        "search-filters",
                                        "search_filters",
                                        dc_intl::tr("Filters"),
                                    )
                                    .on_click(
                                        cx.listener(|this, _, window, cx| {
                                            this.open_search_filters(window, cx);
                                        }),
                                    ),
                                )
                                .child(
                                    button("search-sort", "search_sort", dc_intl::tr("Sort"))
                                        .relative()
                                        .child(self.anchor_probe("search-sort"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(search) = this.search.as_mut() {
                                                search.sort_open = !search.sort_open;
                                            }
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h(px(0.))
                        .child(
                            div()
                                .id("search-results")
                                .size_full()
                                .overflow_y_scroll()
                                .track_scroll(&search.scroll)
                                // `scroller_QHVbp3`: 16px padding, plus the `thin` scroller's stable 8px gutter at the end.
                                .pl(px(16.))
                                .pr(px(24.))
                                .pt(px(16.))
                                // `w && !s.isSearching`: the 400-page warning over the results.
                                .when(page_warning, |this| this.child(self.search_page_warning()))
                                .when(empty, |this| {
                                    this.child(
                                        div()
                                            .py(px(64.))
                                            .px(px(16.))
                                            .flex()
                                            .flex_col()
                                            .items_center()
                                            .gap(px(12.))
                                            .child(icon("search", 36., "--text-muted"))
                                            .child(
                                                div()
                                                    .text_size(px(14.))
                                                    .line_height(px(20.))
                                                    .text_color(color("--text-muted"))
                                                    .text_center()
                                                    .child(dc_intl::t("V6nAfF")),
                                            ),
                                    )
                                })
                                .children(groups)
                                .children((blocked > 0 || ignored > 0).then(|| {
                                    self.blocked_results_line(
                                        blocked,
                                        ignored,
                                        search.show_blocked,
                                        cx,
                                    )
                                })),
                        )
                        .child(super::scrollbar::thin_vertical_fade(search.scroll.clone())),
                )
                .children(self.search_pager(pager_total, search.offset, cx))
                .children(sort_popout)
                .into_any_element(),
        )
    }

    fn search_sort_popout(
        &self,
        shown: String,
        search: &Search,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !search.sort_open {
            return None;
        }
        let anchor = self.tip_anchors.borrow().get("search-sort").copied()?;
        let options = [
            (SortMode::Newest, dc_intl::t("CbaapP")),
            (SortMode::Oldest, dc_intl::t("OukXZj")),
            (SortMode::MostRelevant, dc_intl::t("q8gB52")),
        ];
        let menu = div()
            .id("search-sort-menu")
            .occlude()
            .w(px(188.))
            .p(px(8.))
            .rounded(px(8.))
            .border_1()
            .border_color(color("--border-subtle"))
            .bg(color("--background-surface-high"))
            .shadow(vec![super::shadow_high()])
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                if let Some(search) = this.search.as_mut() {
                    search.sort_open = false;
                }
                cx.notify();
            }))
            .flex()
            .flex_col()
            .gap(px(2.))
            .children(options.into_iter().map(|(mode, label)| {
                let selected = search.sort == mode;
                let shown = shown.clone();
                div()
                    .id(SharedString::from(format!("sort-by-{mode:?}")))
                    .h(px(34.))
                    .px(px(8.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|style| style.bg(color("--interactive-background-hover")))
                    .flex()
                    .items_center()
                    .justify_between()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(search) = this.search.as_mut() {
                            search.sort = mode;
                            search.sort_open = false;
                            search.carried_total = None;
                        }
                        this.fetched.remove(RESULTS_KEY);
                        this.run_search(shown.clone(), cx);
                    }))
                    .child(
                        div()
                            .text_size(px(14.))
                            .line_height(px(18.))
                            .font_weight(FontWeight(500.))
                            .text_color(color("--text-default"))
                            .child(label),
                    )
                    .child(super::settings::radio_dot(selected))
            }));
        Some(
            gpui::deferred(
                gpui::anchored()
                    .anchor(gpui::Anchor::TopRight)
                    .position(gpui::point(anchor.right(), anchor.bottom() + px(8.)))
                    .snap_to_window_with_margin(px(8.))
                    .child(menu),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::match_ranges;

    /// Every range of a match is on a character boundary of the shown text, whatever lower-casing did to the bytes.
    fn assert_on_boundaries(text: &str, ranges: &[std::ops::Range<usize>]) {
        for range in ranges {
            assert!(range.end <= text.len(), "{range:?} past {text:?}");
            assert!(text.is_char_boundary(range.start) && text.is_char_boundary(range.end));
        }
    }

    #[test]
    fn matches_are_offsets_of_the_original_text_when_lower_casing_changes_lengths() {
        // `İ` (2 bytes) lower-cases to `i̇` (3 bytes): offsets in the lower-cased copy run one byte ahead after it.
        let text = "İstanbul'da buluşalım";
        let ranges = match_ranges(text, &["buluş"]);
        assert_eq!(
            ranges.iter().map(|r| &text[r.clone()]).collect::<Vec<_>>(),
            ["buluş"]
        );
        assert_on_boundaries(text, &ranges);
        // The Kelvin sign (3 bytes) lower-cases to `k` (1 byte).
        let text = "\u{212a}elvin kedi";
        let ranges = match_ranges(text, &["kedi", "k"]);
        assert_eq!(
            ranges.iter().map(|r| &text[r.clone()]).collect::<Vec<_>>(),
            ["\u{212a}", "kedi"]
        );
        assert_on_boundaries(text, &ranges);
    }

    #[test]
    fn matches_inside_emoji_and_isolates_stay_on_boundaries() {
        let text = "\u{2068}Çağrı\u{2069} 🎉🎉 ŞİMDİ şimdi";
        let ranges = match_ranges(text, &["çağrı", "🎉", "şi\u{307}mdi\u{307}", "şimdi"]);
        assert_on_boundaries(text, &ranges);
        let shown: Vec<&str> = ranges.iter().map(|r| &text[r.clone()]).collect();
        assert_eq!(shown, ["Çağrı", "🎉🎉", "ŞİMDİ", "şimdi"]);
    }

    #[test]
    #[allow(clippy::single_range_in_vec_init)]
    fn overlapping_words_merge_and_empty_words_match_nothing() {
        assert_eq!(match_ranges("abcdef", &["abc", "cde", ""]), [0..5]);
        assert!(match_ranges("abc", &[]).is_empty());
        assert!(match_ranges("", &["a"]).is_empty());
    }

    use super::{
        blocked_results_text, decode, encode, operators, plain_words, results_body, tabs_payload,
    };

    #[test]
    fn the_blocked_results_line_names_what_it_hides_or_shows() {
        assert_eq!(
            blocked_results_text(2, 0, false),
            "We\u{2019}ve hidden 2 results from users you\u{2019}ve blocked."
        );
        assert_eq!(
            blocked_results_text(1, 2, false),
            "We\u{2019}ve hidden 3 messages from users you\u{2019}ve blocked and ignored."
        );
        assert_eq!(
            blocked_results_text(0, 1, true),
            "Hide 1 message from ignored users"
        );
        assert_eq!(
            blocked_results_text(4, 0, true),
            "Hide 4 messages from blocked users"
        );
    }
    use serde_json::json;

    #[test]
    fn the_dm_wide_search_posts_the_query_under_the_messages_tab() {
        let params = vec![
            format!("content={}", encode("hello world")),
            "author_id=42".to_owned(),
            "has=link".to_owned(),
            "has=image".to_owned(),
            "pinned=true".to_owned(),
            "min_id=100".to_owned(),
            "sort_by=timestamp".to_owned(),
            "sort_order=desc".to_owned(),
            "offset=0".to_owned(),
        ];
        assert_eq!(
            tabs_payload(&params),
            json!({"tabs": {"messages": {
                "content": "hello world", "author_id": ["42"], "has": ["link", "image"],
                "pinned": true, "min_id": "100", "sort_by": "timestamp", "sort_order": "desc",
                "offset": 0, "limit": 25
            }}, "track_exact_total_hits": true})
        );
        assert_eq!(decode(&encode("a b%ç")), "a b%ç");
    }

    #[test]
    fn both_answers_give_the_same_results() {
        let get = json!({"total_results": 3, "messages": []});
        assert_eq!(results_body(&get)["total_results"], 3);
        let tabs = json!({"ok": true, "status": 200,
            "body": {"tabs": {"messages": {"total_results": 5, "messages": []}}}});
        assert_eq!(results_body(&tabs)["total_results"], 5);
        let refused = json!({"ok": false, "status": 0, "body": null, "refused": true});
        assert!(results_body(&refused)["total_results"].is_null());
    }

    #[test]
    fn spaced_filters_do_not_become_message_content() {
        let (filters, content) = operators("from: alice budget mentions:bob has: image");
        assert_eq!(content, "budget");
        assert_eq!(
            filters,
            [
                ("from", "alice".into()),
                ("mentions", "bob".into()),
                ("has", "image".into())
            ]
        );
    }

    #[test]
    fn operators_leave_the_content() {
        let (found, content) = operators("from:onugeccen hello in:#general has:link world");
        assert_eq!(content, "hello world");
        assert_eq!(found.len(), 3);
        assert_eq!(found[1], ("in", "general".to_owned()));
        assert_eq!(plain_words("from:x Fixture"), vec!["fixture".to_owned()]);
    }

    #[test]
    fn the_ctrl_f_filter_is_read_back_as_the_channel_it_names() {
        for (scope, name) in [
            (super::tokens::Scope::Channel("general"), "general"),
            (super::tokens::Scope::Thread("my thread"), "my thread"),
            (super::tokens::Scope::Group("a, b"), "a, b"),
            (super::tokens::Scope::Dm("lorean"), "lorean"),
            (super::tokens::Scope::Thread("say \"hi\""), "say \"hi\""),
        ] {
            let query = format!("{}hello world", super::tokens::prefill(scope));
            let (found, content) = operators(&query);
            assert_eq!(found, vec![("in", name.to_owned())], "{query}");
            assert_eq!(content, "hello world");
        }
        let (found, content) = operators("in: \"my thread\" from:x");
        assert_eq!(found[0], ("in", "my thread".to_owned()));
        assert_eq!((found.len(), content.as_str()), (2, ""));
    }

    #[test]
    fn most_relevant_sort_emits_relevance_and_preserves_tabs_payload() {
        let params = super::sort_query_params(super::SortMode::MostRelevant, 25);
        assert_eq!(
            params,
            vec!["sort_by=relevance", "sort_order=desc", "offset=25"]
        );
        let payload = tabs_payload(&params);
        assert_eq!(payload["tabs"]["messages"]["sort_by"], "relevance");
        assert_eq!(payload["tabs"]["messages"]["sort_order"], "desc");
        assert_eq!(payload["tabs"]["messages"]["offset"], 25);
    }

    #[test]
    fn split_search_highlight_spans_preserves_links_and_skips_spoilers() {
        use dc_markdown::{Kind, Span, Style};

        let spans = vec![
            Span {
                text: "See rust guide".to_owned(),
                style: Style::default(),
                kind: Kind::Text,
            },
            Span {
                text: "https://example.com/rust".to_owned(),
                style: Style::default(),
                kind: Kind::Link("https://example.com/rust".to_owned()),
            },
            Span {
                text: "secret rust".to_owned(),
                style: Style {
                    spoiler: true,
                    ..Style::default()
                },
                kind: Kind::Text,
            },
        ];
        let words = vec!["rust".to_owned()];
        let (out, matched) = super::super::Root::split_search_highlight_spans(&spans, &words);
        assert_eq!(out.len(), matched.len());

        let summary: Vec<(&str, bool, bool)> = out
            .iter()
            .zip(matched.iter())
            .map(|(span, &hit)| {
                (
                    span.text.as_str(),
                    hit,
                    matches!(&span.kind, Kind::Link(url) if url == "https://example.com/rust"),
                )
            })
            .collect();
        assert_eq!(
            summary,
            vec![
                ("See ", false, false),
                ("rust", true, false),
                (" guide", false, false),
                ("https://example.com/", false, true),
                ("rust", true, true),
                ("secret rust", false, false),
            ]
        );
    }
}

#[cfg(all(test, feature = "capture"))]
mod focus_tests {
    use super::Root;
    use crate::net::{Request, RequestQueue, request_channel};
    use gpui::{AppContext, Entity, Focusable, VisualTestContext};

    const GUILD: dc_state::Id = 81_384_788_765_712_384;

    fn root(cx: &mut gpui::TestAppContext) -> (Entity<Root>, RequestQueue, &mut VisualTestContext) {
        let (requests, queue) = request_channel();
        let (updates, _) = tokio::sync::mpsc::unbounded_channel();
        let cx = cx.add_empty_window();
        let root = cx.update(|_, cx| cx.new(|cx| Root::new(requests, updates, cx)));
        root.update_in(cx, |root, window, cx| {
            root.guild = Some(GUILD);
            root.focus_search(window, cx);
        });
        (root, queue, cx)
    }

    fn field(root: &Entity<Root>, cx: &mut VisualTestContext) -> Entity<crate::editor::Editor> {
        root.read_with(cx, |root, _| root.search.as_ref().unwrap().field.clone())
    }

    fn type_and_enter(root: &Entity<Root>, text: &str, cx: &mut VisualTestContext) {
        let field = field(root, cx);
        field.update(cx, |field, cx| field.insert(text, cx));
        assert!(
            root.read_with(cx, |root, _| root.search.as_ref().unwrap().focused),
            "typing opens the filters popout"
        );
        field.update(cx, |field, cx| field.submit(cx));
        cx.run_until_parked();
    }

    fn searched(queue: &mut RequestQueue) -> Vec<String> {
        std::iter::from_fn(|| queue.try_recv())
            .filter_map(|request| match request {
                Request::Fetch { route, .. } if route.contains("/messages/search?") => Some(route),
                _ => None,
            })
            .collect()
    }

    fn assert_field_kept(root: &Entity<Root>, text: &str, cx: &mut VisualTestContext) {
        let field = field(root, cx);
        let (focused, root_focused, kept, caret, popout) = cx.update(|window, cx| {
            let editor = field.read(cx);
            (
                editor.focus_handle(cx).is_focused(window),
                root.read(cx).focus.is_focused(window),
                editor.text().to_owned(),
                editor.collapsed_caret(),
                root.read(cx).search.as_ref().unwrap().focused,
            )
        });
        assert!(focused, "the search field keeps the focus after Enter");
        assert!(
            !root_focused,
            "the window's own handle does not take the focus"
        );
        assert_eq!(kept, text, "the query stays in the field");
        assert_eq!(
            caret,
            Some(text.len()),
            "the caret is at the end of the query"
        );
        assert!(!popout, "the search closes the filters popout");
    }

    #[gpui::test]
    fn empty_join_results_use_the_system_line_and_source_permissions(
        cx: &mut gpui::TestAppContext,
    ) {
        use serde_json::json;
        let (root, _queue, cx) = root(cx);
        root.update(cx, |root, cx| {
            root.stores.dispatch("READY", &json!({
                "user": {"id": "1", "username": "me"},
                "guilds": [{
                    "id": GUILD.to_string(), "properties": {"name": "Example", "owner_id": "2"},
                    "roles": [{"id": GUILD.to_string(), "name": "@everyone", "permissions": "3072"}],
                    "channels": [
                        {"id":"51", "name":"general", "type":0},
                        {"id":"52", "name":"welcome", "type":0,
                         "permission_overwrites":[{"type":1, "id":"1", "allow":"0", "deny":"2048"}]}
                    ]
                }]
            }));
            root.guild = Some(GUILD);
            root.channel = Some(51);
            let mut join = dc_state::Message::from_value(&json!({
                "id":"1581311190500000000", "channel_id":"52", "type":7,
                "author":{"id":"40", "username":"new-member"},
                "content":"", "timestamp":"2026-12-05T12:14:00Z"
            })).unwrap();
            assert!(root.search_system_line(&join, cx).is_some());
            assert!(!root.welcome_cta_shown(&join), "the welcome channel is read-only");
            root.channel = Some(52);
            join.channel_id = 51;
            assert!(root.welcome_cta_shown(&join), "the search result is writable");
            assert!(root.search_system_line(&join, cx).is_some());
            join.author.bot = true;
            assert!(!root.welcome_cta_shown(&join));
            assert!(root.search_system_line(&join, cx).is_some());
            join.kind = dc_state::message_kinds::GUILD_BOOST;
            assert!(root.search_system_line(&join, cx).is_some());
            join.kind = 0;
            assert!(root.search_system_line(&join, cx).is_none());
        });
    }

    #[gpui::test]
    fn enter_searches_and_the_field_keeps_the_focus(cx: &mut gpui::TestAppContext) {
        let (root, mut queue, cx) = root(cx);

        type_and_enter(&root, "hello", cx);
        assert_field_kept(&root, "hello", cx);
        let first = searched(&mut queue);
        assert_eq!(first.len(), 1, "{first:?}");
        assert!(
            first[0].starts_with(&format!("/guilds/{GUILD}/messages/search?content=hello&")),
            "{first:?}"
        );

        // Typing again goes to the field, and Enter sends a second search with the edited query.
        type_and_enter(&root, " world", cx);
        assert_field_kept(&root, "hello world", cx);
        let second = searched(&mut queue);
        assert_eq!(second.len(), 1, "{second:?}");
        assert!(second[0].contains("content=hello%20world&"), "{second:?}");

        // A trailing space stays in the field, so the next word starts after it; the search trims it.
        type_and_enter(&root, " ", cx);
        assert_field_kept(&root, "hello world ", cx);
        let third = searched(&mut queue);
        assert_eq!(third.len(), 1, "{third:?}");
        assert!(third[0].contains("content=hello%20world&"), "{third:?}");
    }

    #[gpui::test]
    fn escape_clears_the_query_then_leaves_the_field_and_closes_the_results(
        cx: &mut gpui::TestAppContext,
    ) {
        let (root, mut queue, cx) = root(cx);
        type_and_enter(&root, "hello", cx);
        assert_eq!(searched(&mut queue).len(), 1);
        let field = field(&root, cx);

        // A typed query: cleared, the popout opens and the field keeps the focus; the results stay.
        root.update_in(cx, |root, window, cx| root.search_escape(window, cx));
        let (focused, text) = cx.update(|window, cx| {
            let editor = field.read(cx);
            (
                editor.focus_handle(cx).is_focused(window),
                editor.text().to_owned(),
            )
        });
        assert!(focused);
        assert_eq!(text, "");
        root.read_with(cx, |root, _| {
            let search = root.search.as_ref().unwrap();
            assert!(search.focused, "the filters popout opens");
            assert_eq!(
                search.shown.as_deref(),
                Some("hello"),
                "the results stay open"
            );
        });

        // An empty query: the field gives the focus up and the results close.
        root.update_in(cx, |root, window, cx| root.search_escape(window, cx));
        cx.run_until_parked();
        let focused = cx.update(|window, cx| field.read(cx).focus_handle(cx).is_focused(window));
        assert!(!focused, "the field gives the focus up");
        root.read_with(cx, |root, _| {
            let search = root.search.as_ref().unwrap();
            assert!(!search.focused);
            assert_eq!(search.shown, None, "the results close");
        });
        assert!(searched(&mut queue).is_empty(), "Escape searches nothing");
    }
}
