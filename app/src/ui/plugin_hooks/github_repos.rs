//! GitHubRepos (`src/equicordplugins/githubRepos`, GPL-3.0-or-later):
//! fetches and displays a user's public GitHub repositories in their profile popout and full profile tab.

use super::super::Root;
use super::super::color;
use crate::net::{Request, ServiceBody};
use crate::plugins::github_repos::{
    RepoInfo, language_color, parse_repos, user_repos_by_id_url, user_repos_by_name_url,
};
use crate::plugins::{self, State};
use dc_state::Id;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px, rgba,
};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

const ID: &str = "GitHubRepos";
const KEY_PREFIX: &str = "plugin-github-repos:";

#[derive(Clone, Copy, Debug)]
struct Cfg {
    show_stars: bool,
    show_language: bool,
}

#[derive(Default)]
struct Cache {
    by_user: HashMap<Id, Option<Vec<RepoInfo>>>,
    in_flight: HashSet<Id>,
}

thread_local! {
    static CACHE: RefCell<Cache> = RefCell::new(Cache::default());
}

fn read_in(state: &State) -> Option<Cfg> {
    if !state.is_on(ID) {
        return None;
    }
    let show_stars = state.value(ID, "showStars").as_bool().unwrap_or(true);
    let show_language = state.value(ID, "showLanguage").as_bool().unwrap_or(true);
    Some(Cfg {
        show_stars,
        show_language,
    })
}

pub(in crate::ui) fn on() -> bool {
    !plugins::bypassed() && plugins::with(read_in).is_some()
}

pub(in crate::ui) fn github_connection(profile: Option<&Value>) -> Option<(String, String)> {
    let arr = profile?["connected_accounts"].as_array()?;
    let conn = arr.iter().find(|c| c["type"].as_str() == Some("github"))?;
    let id = conn["id"].as_str().unwrap_or("").to_owned();
    let name = conn["name"].as_str().unwrap_or("").to_owned();
    if id.is_empty() && name.is_empty() {
        return None;
    }
    Some((id, name))
}

impl Root {
    pub(in crate::ui) fn github_repos_should_show_tab(&self, profile: Option<&Value>) -> bool {
        on() && github_connection(profile).is_some()
    }

    pub(in crate::ui) fn github_repos_ensure(
        &self,
        user_id: Id,
        profile: Option<&Value>,
    ) -> Option<Vec<RepoInfo>> {
        if !on() {
            return None;
        }
        let (gh_id, gh_name) = github_connection(profile)?;
        let cached = CACHE.with(|c| c.borrow().by_user.get(&user_id).cloned());
        if let Some(res) = cached {
            return res;
        }
        let send = CACHE.with(|c| c.borrow_mut().in_flight.insert(user_id));
        if send {
            let url = if !gh_id.is_empty() {
                user_repos_by_id_url(&gh_id)
            } else {
                user_repos_by_name_url(&gh_name)
            };
            let _ = self.requests.send(Request::PluginService {
                key: format!("{KEY_PREFIX}{user_id}"),
                method: reqwest::Method::GET,
                url,
                bearer: None,
                body: ServiceBody::None,
                exchange: false,
            });
        }
        None
    }

    pub(in crate::ui) fn github_repos_fetched(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(uid_str) = key.strip_prefix(KEY_PREFIX) else {
            return false;
        };
        let Ok(uid) = uid_str.parse::<Id>() else {
            return true;
        };
        let parsed = if body["ok"].as_bool() == Some(true) {
            Some(parse_repos(&body["body"]))
        } else {
            None
        };
        CACHE.with(|c| {
            let mut st = c.borrow_mut();
            st.in_flight.remove(&uid);
            st.by_user.insert(uid, parsed);
        });
        cx.notify();
        true
    }

    pub(in crate::ui) fn github_repos_popout_card(
        &self,
        user_id: Id,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let cfg = (!plugins::bypassed())
            .then(|| plugins::with(read_in))
            .flatten()?;
        let profile = self.fetched.get(&format!("profile:{user_id}"));
        let repos = self.github_repos_ensure(user_id, profile)?;
        if repos.is_empty() {
            return None;
        }
        let count = repos.len();
        let top = repos.into_iter().take(3).collect::<Vec<_>>();
        Some(
            div()
                .id(SharedString::from(format!("github-popout-{user_id}")))
                .mt(px(8.))
                .p(px(10.))
                .rounded(px(8.))
                .bg(color("--background-surface-higher"))
                .border_1()
                .border_color(color("--border-subtle"))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .text_size(px(12.))
                        .font_weight(FontWeight(600.))
                        .text_color(color("--text-strong"))
                        .child(format!("GitHub Repositories ({count})")),
                )
                .children(top.into_iter().enumerate().map(|(i, repo)| {
                    let url = repo.html_url.clone();
                    let label = repo.name.clone();
                    div()
                        .id(SharedString::from(format!("gh-pop-repo-{user_id}-{i}")))
                        .px(px(6.))
                        .py(px(4.))
                        .rounded(px(4.))
                        .cursor_pointer()
                        .hover(|s| s.bg(color("--background-mod-subtle")))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.follow_link(&url, &label, cx);
                        }))
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight(500.))
                                .text_color(color("--text-link"))
                                .truncate()
                                .child(repo.name),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .when_some(
                                    cfg.show_language.then_some(repo.language).flatten(),
                                    |row, lang| {
                                        let rgb = language_color(&lang);
                                        row.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(4.))
                                                .child(
                                                    div()
                                                        .size(px(8.))
                                                        .rounded_full()
                                                        .bg(rgba((rgb << 8) | 0xff)),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(11.))
                                                        .text_color(color("--text-muted"))
                                                        .child(lang),
                                                ),
                                        )
                                    },
                                )
                                .when(cfg.show_stars, |row| {
                                    row.child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(color("--text-muted"))
                                            .child(format!("★ {}", repo.stargazers_count)),
                                    )
                                }),
                        )
                }))
                .into_any_element(),
        )
    }

    pub(in crate::ui) fn github_repos_panel(
        &self,
        user_id: Id,
        profile: Option<&Value>,
        strong: gpui::Hsla,
        default: gpui::Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(cfg) = (!plugins::bypassed())
            .then(|| plugins::with(read_in))
            .flatten()
        else {
            return div().into_any_element();
        };
        let Some(repos) = self.github_repos_ensure(user_id, profile) else {
            return div()
                .pt(px(20.))
                .text_size(px(14.))
                .text_color(default)
                .child("Loading repositories...")
                .into_any_element();
        };
        if repos.is_empty() {
            return div()
                .pt(px(20.))
                .text_size(px(14.))
                .text_color(default)
                .child("No public repositories found.")
                .into_any_element();
        }
        div()
            .pt(px(16.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .children(repos.into_iter().take(30).enumerate().map(|(i, repo)| {
                let url = repo.html_url.clone();
                let title = repo.name.clone();
                div()
                    .id(SharedString::from(format!("gh-tab-repo-{user_id}-{i}")))
                    .p(px(12.))
                    .rounded(px(8.))
                    .bg(color("--background-surface-higher"))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .cursor_pointer()
                    .hover(|s| s.bg(color("--background-mod-subtle")))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.follow_link(&url, &title, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(strong)
                                    .child(repo.name),
                            )
                            .when(cfg.show_stars, |row| {
                                row.child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(default)
                                        .child(format!("★ {}", repo.stargazers_count)),
                                )
                            }),
                    )
                    .when_some(repo.description, |col, desc| {
                        col.child(div().text_size(px(13.)).text_color(default).child(desc))
                    })
                    .when_some(
                        cfg.show_language.then_some(repo.language).flatten(),
                        |col, lang| {
                            let rgb = language_color(&lang);
                            col.child(
                                div()
                                    .mt(px(2.))
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .size(px(8.))
                                            .rounded_full()
                                            .bg(rgba((rgb << 8) | 0xff)),
                                    )
                                    .child(
                                        div().text_size(px(12.)).text_color(default).child(lang),
                                    ),
                            )
                        },
                    )
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_by_default_and_reads_settings() {
        let mut state = State::default();
        assert!(read_in(&state).is_none());
        state.set_enabled(ID, true);
        let cfg = read_in(&state).expect("enabled");
        assert!(cfg.show_stars && cfg.show_language);
    }
}
