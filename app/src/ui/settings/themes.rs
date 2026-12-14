//! Settings -> Themes page (Local `.theme.css`, Theme Store, Online Theme Links, QuickCSS)
//! and runtime hooks for remote `@import`/font/wallpaper fetches, hot-reload, and font registration.

use super::client_theme::solid;
use super::{ButtonKind, button, color, divider, render};
use crate::editor::{Editor, EditorEvent};
use crate::net::Request;
use crate::themes::{self, StoreEntry};
use crate::ui::{MONO, Root, editor_style};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, StyledImage as _, Window, div, px,
};
use serde_json::Value;
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashSet;
use std::time::{Duration, Instant};

const STORE_FETCH_KEY: &str = "theme:store:bd";
const STORE_INSTALL_PREFIX: &str = "theme:store:install:";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ThemesTab {
    #[default]
    Local,
    Store,
    Online,
    QuickCss,
}

impl ThemesTab {
    const ALL: &'static [Self] = &[Self::Local, Self::Store, Self::Online, Self::QuickCss];

    fn label(self) -> &'static str {
        match self {
            Self::Local => "Temas locais",
            Self::Store => "Loja de temas",
            Self::Online => "Temas online",
            Self::QuickCss => "QuickCSS",
        }
    }
}

struct ThemesUiState {
    tab: ThemesTab,
    store_search: Option<Entity<Editor>>,
    online_editor: Option<Entity<Editor>>,
    quick_css_editor: Option<Entity<Editor>>,
    installing_ids: HashSet<String>,
    last_hot_reload: Instant,
    fallback_fonts_requested: HashSet<String>,
    fallback_fonts_registered: HashSet<String>,
}

impl Default for ThemesUiState {
    fn default() -> Self {
        Self {
            tab: ThemesTab::Local,
            store_search: None,
            online_editor: None,
            quick_css_editor: None,
            installing_ids: HashSet::new(),
            last_hot_reload: Instant::now() - Duration::from_secs(10),
            fallback_fonts_requested: HashSet::new(),
            fallback_fonts_registered: HashSet::new(),
        }
    }
}

thread_local! {
    static UI_STATE: RefCell<ThemesUiState> = RefCell::new(ThemesUiState::default());
}

fn open_themes_folder() {
    let Some(dir) = themes::themes_dir() else {
        return;
    };
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer.exe").arg(&dir).spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("xdg-open").arg(&dir).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(&dir).spawn();
    }
}

fn heading(text: &'static str) -> AnyElement {
    div()
        .text_size(px(20.))
        .line_height(px(24.))
        .font_weight(FontWeight(600.))
        .text_color(color("--text-strong"))
        .child(text)
        .into_any_element()
}

fn subtle(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(px(14.))
        .line_height(px(18.))
        .text_color(color("--text-subtle"))
        .child(text.into())
}

fn small_btn(
    id: impl Into<SharedString>,
    label: &'static str,
    kind: ButtonKind,
) -> gpui::Stateful<gpui::Div> {
    let elem_id: SharedString = id.into();
    let inner_id: SharedString = format!("{elem_id}-btn").into();
    div()
        .id(elem_id)
        .cursor_pointer()
        .child(button(inner_id, label, kind))
}

fn tag_chip(text: impl Into<SharedString>, accent: bool) -> AnyElement {
    div()
        .px(px(7.))
        .py(px(2.))
        .rounded(px(4.))
        .bg(if accent {
            color("--background-brand")
        } else {
            color("--background-mod-subtle")
        })
        .text_size(px(11.))
        .line_height(px(14.))
        .font_weight(FontWeight(600.))
        .text_color(if accent {
            color("--white")
        } else {
            color("--text-muted")
        })
        .child(text.into())
        .into_any_element()
}

impl Root {
    /// Called each frame from `Root::render`: drives remote CSS/font/wallpaper fetches,
    /// registers newly downloaded `@font-face` fonts into GPUI, and hot-reloads local `.theme.css`
    /// files when the Themes page is open.
    pub(in crate::ui) fn themes_sync_runtime(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Hot-reload local `.theme.css` files every 1.5s while the Themes settings page is open.
        let on_themes_page = self
            .settings
            .as_ref()
            .is_some_and(|open| open.page == super::Page::Themes);
        if on_themes_page {
            let should_scan = UI_STATE.with(|s| {
                let mut st = s.borrow_mut();
                if st.last_hot_reload.elapsed() >= Duration::from_millis(1500) {
                    st.last_hot_reload = Instant::now();
                    true
                } else {
                    false
                }
            });
            if should_scan && themes::check_hot_reload() {
                cx.notify();
            }
        }

        if !themes::is_active() {
            return;
        }
        let base_theme = crate::ui::theme();

        // 1. Dispatch any pending remote CSS `@import` / Online URL / `@font-face` / wallpaper fetches
        for fetch in themes::take_pending_fetches(base_theme) {
            let key = fetch.request_key();
            let _ = self.requests.send(Request::PluginFetchBytes {
                key,
                url: fetch.url,
            });
        }

        // 2. Register any newly downloaded `@font-face` files into GPUI's DirectWrite/text system
        let new_fonts = themes::take_unregistered_font_bytes(base_theme);
        if !new_fonts.is_empty() {
            let cows: Vec<Cow<'static, [u8]>> = new_fonts.into_iter().map(Cow::Owned).collect();
            let _ = window.text_system().add_fonts(cows);
        }

        // 3. Fallback: if a theme sets `--font: 'Figtree'` or `--code-font: 'JetBrains Mono'` without
        //    an `@font-face` rule, reuse the built-in Google Fonts downloader & cache seamlessly!
        for maybe_family in [
            themes::active_ui_font(base_theme),
            themes::active_code_font(base_theme),
        ] {
            let Some(family) = maybe_family else {
                continue;
            };
            let already_reg = UI_STATE.with(|s| s.borrow().fallback_fonts_registered.contains(&family));
            if already_reg {
                continue;
            }
            let cached = crate::plugins::font_loader::load_cached_faces(&family);
            if !cached.is_empty() {
                let cows: Vec<Cow<'static, [u8]>> = cached.into_iter().map(Cow::Owned).collect();
                let _ = window.text_system().add_fonts(cows);
                UI_STATE.with(|s| {
                    s.borrow_mut().fallback_fonts_registered.insert(family);
                });
                continue;
            }
            let should_req = UI_STATE.with(|s| {
                let mut st = s.borrow_mut();
                st.fallback_fonts_requested.insert(family.clone())
            });
            if should_req {
                let _ = self.requests.send(Request::PluginFontLoad {
                    key: format!("theme:gfont:{family}"),
                    family,
                });
            }
        }
    }

    /// Handles `Update::Fetched` responses belonging to custom themes, `@import`s, fonts, wallpapers, and Store.
    pub(in crate::ui) fn themes_fetched(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if key == STORE_FETCH_KEY {
            let bytes = decode_b64_field(body);
            let err = body["error"].as_str();
            themes::apply_store_catalog_response(bytes.as_deref(), err);
            cx.notify();
            return true;
        }
        if let Some(slug) = key.strip_prefix(STORE_INSTALL_PREFIX) {
            UI_STATE.with(|s| {
                s.borrow_mut().installing_ids.remove(slug);
            });
            let Some(bytes) = decode_b64_field(body) else {
                let msg = body["error"]
                    .as_str()
                    .unwrap_or("Failed to download theme file.");
                self.put_app_toast(msg.to_owned(), false, cx);
                cx.notify();
                return true;
            };
            match std::str::from_utf8(&bytes) {
                Ok(css) => match themes::install_local_theme(slug, css) {
                    Ok(filename) => {
                        let meta = dc_themes::parse_meta(css, slug);
                        self.show_success_toast(
                            format!("Installed & enabled {} ({filename})", meta.name),
                            cx,
                        );
                    }
                    Err(err) => {
                        self.put_app_toast(format!("Install failed: {err}"), false, cx);
                    }
                },
                Err(_) => {
                    self.put_app_toast("Downloaded theme is not valid UTF-8 CSS.".to_owned(), false, cx);
                }
            }
            cx.notify();
            return true;
        }
        if let Some(family) = key.strip_prefix("theme:gfont:") {
            if body["ok"].as_bool() == Some(true) {
                UI_STATE.with(|s| {
                    s.borrow_mut().fallback_fonts_registered.remove(family);
                });
                cx.notify();
            }
            return true;
        }
        if key.starts_with("theme:css:")
            || key.starts_with("theme:font:")
            || key.starts_with("theme:bg:")
        {
            let bytes = decode_b64_field(body);
            let err = body["error"].as_str();
            themes::handle_fetched_bytes(key, bytes.as_deref(), err);
            cx.notify();
            return true;
        }
        false
    }

    /// Settings -> CloudCord -> Themes page.
    pub(super) fn themes_page(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        themes::init();
        let cfg = themes::config_snapshot();
        let active_tab = UI_STATE.with(|s| s.borrow().tab);
        let base_theme = crate::ui::theme();
        let diag = themes::diagnostics(base_theme);

        // Master enable switch + top tab bar
        let master = render::plain_switch(
            "themes-master-switch".into(),
            cfg.enabled,
            |_, on| {
                themes::set_master_enabled(on);
            },
            cx,
        )
        .into_any_element();

        let master_row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(16.))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(16.))
                            .line_height(px(20.))
                            .font_weight(FontWeight(500.))
                            .text_color(color("--text-strong"))
                            .child("Enable Custom Themes & QuickCSS"),
                    )
                    .child(subtle(
                        "Load BetterDiscord & Vencord .theme.css files, Online Theme Links, Google Fonts, wallpapers, and live QuickCSS natively in GPUI.",
                    )),
            )
            .child(master);

        let tab_bar = div()
            .flex()
            .flex_wrap()
            .gap(px(8.))
            .children(ThemesTab::ALL.iter().copied().map(|tab| {
                let selected = tab == active_tab;
                div()
                    .id(SharedString::from(format!("themes-tab-{tab:?}")))
                    .px(px(12.))
                    .py(px(7.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .bg(if selected {
                        color("--background-brand")
                    } else {
                        color("--background-mod-subtle")
                    })
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .font_weight(FontWeight(500.))
                    .text_color(if selected {
                        color("--white")
                    } else {
                        color("--interactive-text-default")
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        UI_STATE.with(|s| s.borrow_mut().tab = tab);
                        if tab == ThemesTab::Store && themes::mark_store_loading() {
                            let _ = this.requests.send(Request::PluginFetchBytes {
                                key: STORE_FETCH_KEY.to_owned(),
                                url: themes::BETTERDISCORD_STORE_URL.to_owned(),
                            });
                        }
                        cx.notify();
                    }))
                    .child(tab.label())
            }));

        let mut out = vec![
            heading("Themes"),
            master_row.into_any_element(),
            tab_bar.into_any_element(),
            divider(),
        ];

        match active_tab {
            ThemesTab::Local => out.extend(self.themes_local_tab(&cfg, &diag, cx)),
            ThemesTab::Store => out.extend(self.themes_store_tab(cx)),
            ThemesTab::Online => out.extend(self.themes_online_tab(&cfg, cx)),
            ThemesTab::QuickCss => out.extend(self.themes_quick_css_tab(&cfg, &diag, cx)),
        }

        // Diagnostics card whenever custom themes or QuickCSS are active
        if cfg.has_any_active() {
            out.push(divider());
            out.push(self.themes_diagnostics_card(base_theme, &diag));
        }

        out
    }

    fn themes_local_tab(
        &mut self,
        _cfg: &themes::ThemesConfig,
        _diag: &dc_themes::ThemeDiagnostics,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let local = themes::local_themes_snapshot();
        let dir_label = themes::themes_dir()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "%LOCALAPPDATA%\\cloudcord\\themes".to_owned());

        let actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(
                small_btn("themes-open-folder", "Open Themes Folder", ButtonKind::Primary)
                    .on_click(cx.listener(|_, _, _, _| {
                        open_themes_folder();
                    })),
            )
            .child(
                small_btn("themes-reload-local", "Reload Themes", ButtonKind::Secondary)
                    .on_click(cx.listener(|this, _, _, cx| {
                        themes::check_hot_reload();
                        this.show_success_toast("Reloaded local themes".to_owned(), cx);
                        cx.notify();
                    })),
            )
            .child(
                small_btn("themes-refresh-cache", "Refresh Imports", ButtonKind::Secondary)
                    .on_click(cx.listener(|this, _, _, cx| {
                        themes::refresh_remote_cache();
                        this.show_success_toast("Refreshing remote @import cache...".to_owned(), cx);
                        cx.notify();
                    })),
            );

        let mut out = vec![
            subtle(format!(
                "Drop BetterDiscord or Vencord .theme.css files into {dir_label}. Edits hot-reload automatically."
            ))
            .into_any_element(),
            actions.into_any_element(),
        ];

        if local.is_empty() {
            out.push(
                div()
                    .p(px(16.))
                    .rounded(px(8.))
                    .bg(solid("--background-surface-high"))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--text-strong"))
                            .child("No local themes installed yet"),
                    )
                    .child(subtle(
                        "Drop a .theme.css file into the themes folder, or open the Theme Store tab to install popular themes in one click.",
                    ))
                    .child(
                        div().pt(px(4.)).child(
                            small_btn("themes-go-store", "Browse Theme Store", ButtonKind::Primary)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    UI_STATE.with(|s| s.borrow_mut().tab = ThemesTab::Store);
                                    if themes::mark_store_loading() {
                                        let _ = this.requests.send(Request::PluginFetchBytes {
                                            key: STORE_FETCH_KEY.to_owned(),
                                            url: themes::BETTERDISCORD_STORE_URL.to_owned(),
                                        });
                                    }
                                    cx.notify();
                                })),
                        ),
                    )
                    .into_any_element(),
            );
            return out;
        }

        let mut list = div().flex().flex_col().gap(px(10.));
        for item in local {
            let fname_toggle = item.filename.clone();
            let fname_del = item.filename.clone();
            let toggle = render::plain_switch(
                SharedString::from(format!("theme-toggle-{}", item.filename)),
                item.enabled,
                move |_, on| {
                    themes::toggle_local_theme(&fname_toggle, on);
                },
                cx,
            )
            .into_any_element();
            let mut subtitle_parts = Vec::new();
            if !item.meta.author.is_empty() {
                subtitle_parts.push(format!("by {}", item.meta.author));
            }
            if !item.meta.version.is_empty() {
                subtitle_parts.push(format!("v{}", item.meta.version));
            }
            subtitle_parts.push(item.filename.clone());
            let subtitle_text = subtitle_parts.join(" · ");

            let card = div()
                .p(px(14.))
                .rounded(px(8.))
                .bg(solid("--background-surface-high"))
                .border_1()
                .border_color(if item.enabled {
                    color("--background-brand")
                } else {
                    color("--border-subtle")
                })
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .text_size(px(15.))
                                .font_weight(FontWeight(600.))
                                .text_color(color("--text-strong"))
                                .child(item.meta.name.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(color("--text-muted"))
                                .child(subtitle_text),
                        )
                        .when(!item.meta.description.is_empty(), |d| {
                            d.child(subtle(item.meta.description.clone()))
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            small_btn(
                                SharedString::from(format!("theme-del-{}", item.filename)),
                                "Delete",
                                ButtonKind::Secondary,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                match themes::delete_local_theme(&fname_del) {
                                    Ok(()) => {
                                        this.show_success_toast(
                                            format!("Deleted {fname_del}"),
                                            cx,
                                        );
                                    }
                                    Err(err) => {
                                        this.put_app_toast(format!("Delete failed: {err}"), false, cx);
                                    }
                                }
                                cx.notify();
                            })),
                        )
                        .child(toggle),
                );
            list = list.child(card);
        }
        out.push(list.into_any_element());
        out
    }

    fn themes_store_tab(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let search_ed = UI_STATE.with(|s| {
            let mut st = s.borrow_mut();
            if let Some(ed) = &st.store_search {
                return ed.clone();
            }
            let ed = cx.new(|cx| {
                let mut e = Editor::new(editor_style(), cx);
                e.set_single_line(true);
                e.set_spellcheck(false);
                e.set_placeholder("Buscar temas (Catppuccin, Midnight, ClearVision, Nord...)".to_owned());
                e
            });
            cx.subscribe(&ed, |_, _, event: &EditorEvent, cx| {
                if matches!(event, EditorEvent::Edited) {
                    cx.notify();
                }
            })
            .detach();
            st.store_search = Some(ed.clone());
            ed
        });

        let query = search_ed.read(cx).text().trim().to_lowercase();
        let (all_entries, loading, store_err) = themes::store_snapshot();
        let local_items = themes::local_themes_snapshot();
        let local_files: HashSet<String> = local_items
            .iter()
            .map(|t| t.filename.to_ascii_lowercase())
            .collect();
        let enabled_files: HashSet<String> = local_items
            .iter()
            .filter(|t| t.enabled)
            .map(|t| t.filename.to_ascii_lowercase())
            .collect();
        let installing = UI_STATE.with(|s| s.borrow().installing_ids.clone());

        let filtered: Vec<StoreEntry> = all_entries
            .into_iter()
            .filter(|e| {
                if query.is_empty() {
                    return true;
                }
                e.name.to_lowercase().contains(&query)
                    || e.author.to_lowercase().contains(&query)
                    || e.description.to_lowercase().contains(&query)
                    || e.tags.iter().any(|t| t.to_lowercase().contains(&query))
            })
            .take(36)
            .collect();

        let search_row = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(8.))
                    .bg(solid("--input-background-default"))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .child(search_ed),
            )
            .child(
                small_btn(
                    "themes-store-refresh",
                    if loading { "Carregando..." } else { "Carregar loja BetterDiscord" },
                    ButtonKind::Secondary,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    let _ = this.requests.send(Request::PluginFetchBytes {
                        key: STORE_FETCH_KEY.to_owned(),
                        url: themes::BETTERDISCORD_STORE_URL.to_owned(),
                    });
                    cx.notify();
                })),
            );

        let mut out = vec![
            subtle(
                "Instale em um clique temas verificados do Vencord e BetterDiscord direto na sua pasta local de temas.",
            )
            .into_any_element(),
            search_row.into_any_element(),
        ];

        if let Some(err) = store_err {
            out.push(
                div()
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(6.))
                    .bg(color("--background-feedback-mod-warning"))
                    .text_size(px(13.))
                    .text_color(color("--text-default"))
                    .child(format!("BetterDiscord API notice: {err} (Curated catalog is still ready below.)"))
                    .into_any_element(),
            );
        }

        let mut grid = div().flex().flex_col().gap(px(10.));
        for entry in filtered {
            let slug = entry.id.clone();
            let dl_url = entry.download_url.clone();
            let expected_file = format!("{}.theme.css", slug.to_ascii_lowercase());
            let is_installed = local_files.contains(&expected_file);
            let is_enabled = enabled_files.contains(&expected_file);
            let is_installing = installing.contains(&slug);
            let toggle_file = expected_file.clone();

            let btn_label = if is_installing {
                "Instalando..."
            } else if is_installed {
                "Reinstalar"
            } else {
                "Instalar e ativar"
            };
            let btn_kind = if is_installed {
                ButtonKind::Secondary
            } else {
                ButtonKind::Primary
            };

            let mut meta_line = format!("by {}", entry.author);
            if !entry.version.is_empty() {
                meta_line.push_str(&format!(" · v{}", entry.version));
            }
            if entry.downloads > 0 {
                meta_line.push_str(&format!(" · {} downloads", entry.downloads));
            }

            let mut tags_row = div().flex().flex_wrap().gap(px(4.));
            if entry.curated {
                tags_row = tags_row.child(tag_chip("Verified", true));
            }
            for t in &entry.tags {
                tags_row = tags_row.child(tag_chip(t.clone(), false));
            }

            let card = div()
                .p(px(14.))
                .rounded(px(8.))
                .bg(solid("--background-surface-high"))
                .border_1()
                .border_color(color("--border-subtle"))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(if let Some(thumb) = entry.thumbnail_url.clone() {
                    div()
                        .w(px(148.))
                        .h(px(82.))
                        .flex_shrink_0()
                        .rounded(px(6.))
                        .overflow_hidden()
                        .bg(solid("--background-base-lower"))
                        .border_1()
                        .border_color(color("--border-subtle"))
                        .child(
                            gpui::img(SharedString::from(thumb))
                                .w(px(148.))
                                .h(px(82.))
                                .object_fit(gpui::ObjectFit::Cover),
                        )
                        .into_any_element()
                } else {
                    let (bg, side, accent, text) = match entry.id.as_str() {
                        id if id.contains("mocha") => (0x1e1e2e, 0x181825, 0xcba6f7, 0xcdd6f4),
                        id if id.contains("macchiato") => (0x24273a, 0x1e2030, 0xc6a0f6, 0xcad3f5),
                        id if id.contains("frappe") => (0x303446, 0x292c3c, 0xca9ee6, 0xc6d0f5),
                        id if id.contains("latte") => (0xeff1f5, 0xe6e9ef, 0x8839ef, 0x4c4f69),
                        id if id.contains("rose") => (0x191724, 0x1f1d2e, 0xebbcba, 0xe0def4),
                        id if id.contains("nord") => (0x2e3440, 0x242933, 0x88c0d0, 0xeceff4),
                        id if id.contains("system24") => (0x0c0c0c, 0x141414, 0xa6e3a1, 0xd4d4d4),
                        id if id.contains("clearvision") => (0x0f172a, 0x1e293b, 0x38bdf8, 0xf8fafc),
                        id if id.contains("midnight") => (0x121218, 0x181822, 0x5865f2, 0xe6e6f0),
                        _ => (0x1e1f22, 0x2b2d31, 0x5865f2, 0xf2f3f5),
                    };
                    div()
                        .w(px(148.))
                        .h(px(82.))
                        .flex_shrink_0()
                        .rounded(px(6.))
                        .overflow_hidden()
                        .bg(gpui::rgb(bg))
                        .border_1()
                        .border_color(color("--border-subtle"))
                        .flex()
                        .child(
                            div()
                                .w(px(38.))
                                .h_full()
                                .bg(gpui::rgb(side))
                                .p(px(6.))
                                .flex()
                                .flex_col()
                                .gap(px(5.))
                                .child(div().w(px(22.)).h(px(7.)).rounded(px(3.)).bg(gpui::rgb(accent)))
                                .child(div().w(px(26.)).h(px(5.)).rounded(px(2.)).bg(gpui::rgb(text)).opacity(0.35))
                                .child(div().w(px(20.)).h(px(5.)).rounded(px(2.)).bg(gpui::rgb(text)).opacity(0.25)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .p(px(8.))
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .child(div().w(px(64.)).h(px(7.)).rounded(px(3.)).bg(gpui::rgb(text)).opacity(0.85))
                                .child(div().w(px(84.)).h(px(5.)).rounded(px(2.)).bg(gpui::rgb(text)).opacity(0.4))
                                .child(div().w(px(52.)).h(px(5.)).rounded(px(2.)).bg(gpui::rgb(accent)).opacity(0.75)),
                        )
                        .into_any_element()
                })
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .text_size(px(15.))
                                        .font_weight(FontWeight(600.))
                                        .text_color(color("--text-strong"))
                                        .child(entry.name.clone()),
                                )
                                .child(tags_row),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(color("--text-muted"))
                                .child(meta_line),
                        )
                        .when(!entry.description.is_empty(), |d| {
                            d.child(subtle(entry.description.clone()))
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .when(is_installed, |d| {
                            d.child(
                                small_btn(
                                    SharedString::from(format!("theme-store-toggle-{}", entry.id)),
                                    if is_enabled { "Desativar" } else { "Ativar" },
                                    if is_enabled { ButtonKind::Secondary } else { ButtonKind::Primary },
                                )
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    themes::toggle_local_theme(&toggle_file, !is_enabled);
                                    cx.notify();
                                })),
                            )
                        })
                        .child(
                            small_btn(
                                SharedString::from(format!("theme-store-install-{}", entry.id)),
                                btn_label,
                                btn_kind,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let already = UI_STATE.with(|s| !s.borrow_mut().installing_ids.insert(slug.clone()));
                                if already {
                                    return;
                                }
                                let _ = this.requests.send(Request::PluginFetchBytes {
                                    key: format!("{STORE_INSTALL_PREFIX}{slug}"),
                                    url: dl_url.clone(),
                                });
                                cx.notify();
                            })),
                        ),
                );
            grid = grid.child(card);
        }
        out.push(grid.into_any_element());
        out
    }

    fn themes_online_tab(
        &mut self,
        cfg: &themes::ThemesConfig,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let initial = cfg.online_urls.join("\n");
        let ed = UI_STATE.with(|s| {
            let mut st = s.borrow_mut();
            if let Some(ed) = &st.online_editor {
                return ed.clone();
            }
            let ed = cx.new(|cx| {
                let mut e = Editor::new(editor_style(), cx);
                e.set_single_line(false);
                e.set_enter_inserts_newline(true);
                e.set_spellcheck(false);
                e.set_placeholder(
                    "Paste HTTPS theme URLs (one per line), e.g.\nhttps://catppuccin.github.io/discord/dist/catppuccin-mocha.theme.css".to_owned(),
                );
                e.set_text(&initial);
                e
            });
            st.online_editor = Some(ed.clone());
            ed
        });
        let ed_apply = ed.clone();
        let ed_clear = ed.clone();

        let actions = div()
            .flex()
            .gap(px(8.))
            .child(
                small_btn("themes-online-apply", "Apply Online Themes", ButtonKind::Primary)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let text = ed_apply.read(cx).text().to_owned();
                        themes::set_online_urls_text(&text);
                        this.show_success_toast("Saved online theme links".to_owned(), cx);
                        cx.notify();
                    })),
            )
            .child(
                small_btn("themes-online-refresh", "Refresh Cache", ButtonKind::Secondary)
                    .on_click(cx.listener(|this, _, _, cx| {
                        themes::refresh_remote_cache();
                        this.show_success_toast("Re-downloading online themes...".to_owned(), cx);
                        cx.notify();
                    })),
            )
            .child(
                small_btn("themes-online-clear", "Clear All", ButtonKind::Secondary).on_click(
                    cx.listener(move |_, _, _, cx| {
                        ed_clear.update(cx, |e, _| e.set_text(""));
                        themes::set_online_urls_text("");
                        cx.notify();
                    }),
                ),
            );

        vec![
            subtle(
                "Paste raw HTTPS links to Vencord or BetterDiscord .theme.css files (one per line). Links are fetched without Discord headers/cookies and cached locally.",
            )
            .into_any_element(),
            div()
                .p(px(10.))
                .min_h(px(140.))
                .rounded(px(8.))
                .bg(solid("--input-background-default"))
                .border_1()
                .border_color(color("--border-subtle"))
                .font_family(MONO)
                .child(ed)
                .into_any_element(),
            actions.into_any_element(),
        ]
    }

    fn themes_quick_css_tab(
        &mut self,
        cfg: &themes::ThemesConfig,
        _diag: &dc_themes::ThemeDiagnostics,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let initial = cfg.quick_css.clone();
        let ed = UI_STATE.with(|s| {
            let mut st = s.borrow_mut();
            if let Some(ed) = &st.quick_css_editor {
                return ed.clone();
            }
            let ed = cx.new(|cx| {
                let mut e = Editor::new(editor_style(), cx);
                e.set_single_line(false);
                e.set_enter_inserts_newline(true);
                e.set_spellcheck(false);
                e.set_reports_all_edits(true);
                e.set_placeholder(
                    "/* Live QuickCSS (overrides active themes) */\n:root {\n  --background-base-low: #1e1e2e;\n  --background-base-lower: #181825;\n  --background-base-lowest: #11111b;\n  --brand-500: #cba6f7;\n  --text-default: #cdd6f4;\n}".to_owned(),
                );
                e.set_text(&initial);
                e
            });
            cx.subscribe(&ed, |_, entity, event: &EditorEvent, cx| {
                if matches!(event, EditorEvent::Edited) {
                    let css = entity.read(cx).text().to_owned();
                    themes::set_quick_css(css);
                    cx.notify();
                }
            })
            .detach();
            st.quick_css_editor = Some(ed.clone());
            ed
        });
        let ed_clear = ed.clone();

        let toggle = render::plain_switch(
            "themes-quickcss-switch".into(),
            cfg.quick_css_enabled,
            |_, on| {
                themes::set_quick_css_enabled(on);
            },
            cx,
        )
        .into_any_element();

        let header_row = div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-strong"))
                    .child("Enable QuickCSS (live apply as you type)"),
            )
            .child(toggle);

        let actions = div()
            .flex()
            .gap(px(8.))
            .child(
                small_btn("themes-quickcss-clear", "Clear QuickCSS", ButtonKind::Secondary)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        ed_clear.update(cx, |e, _| e.set_text(""));
                        themes::set_quick_css(String::new());
                        cx.notify();
                    })),
            );

        vec![
            header_row.into_any_element(),
            div()
                .p(px(10.))
                .min_h(px(220.))
                .rounded(px(8.))
                .bg(solid("--input-background-default"))
                .border_1()
                .border_color(color("--border-subtle"))
                .font_family(MONO)
                .child(ed)
                .into_any_element(),
            actions.into_any_element(),
        ]
    }

    fn themes_diagnostics_card(
        &self,
        base_theme: dc_tokens::Theme,
        diag: &dc_themes::ThemeDiagnostics,
    ) -> AnyElement {
        let ui_font = themes::active_ui_font(base_theme).unwrap_or_else(|| "Default (gg sans)".to_owned());
        let code_font = themes::active_code_font(base_theme).unwrap_or_else(|| "Default (gg mono)".to_owned());
        let bg_label = match themes::active_background(base_theme) {
            Some(bg) if bg.image_url.is_some() => {
                if bg.blur_px > 0.5 {
                    format!("Wallpaper image (blur {:.0}px)", bg.blur_px)
                } else {
                    "Wallpaper image".to_owned()
                }
            }
            Some(bg) if bg.gradient.is_some() => "CSS linear-gradient".to_owned(),
            _ => "None".to_owned(),
        };

        let summary = format!(
            "{} color tokens applied · {} custom vars · {} @import(s) · {} @font-face(s)",
            diag.resolved_tokens,
            diag.custom_vars_count,
            diag.import_urls.len(),
            diag.font_faces_count,
        );

        let mut card = div()
            .p(px(14.))
            .rounded(px(8.))
            .bg(solid("--background-surface-high"))
            .border_1()
            .border_color(color("--border-subtle"))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-strong"))
                    .child("Active Theme Engine Status"),
            )
            .child(subtle(summary))
            .child(subtle(format!(
                "UI font: {ui_font} · Code font: {code_font} · Backdrop: {bg_label}"
            )));

        if diag.unsupported_rules > 0 {
            let sample_preview = if diag.unsupported_samples.is_empty() {
                String::new()
            } else {
                format!(
                    " (e.g. {})",
                    diag.unsupported_samples
                        .iter()
                        .take(3)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            };
            card = card.child(subtle(format!(
                "{} Chromium-DOM structural CSS rules skipped (not applicable to native GPUI){sample_preview}",
                diag.unsupported_rules
            )));
        }

        card.into_any_element()
    }
}

fn decode_b64_field(body: &Value) -> Option<Vec<u8>> {
    use base64::Engine as _;
    let b64 = body["b64"].as_str()?;
    base64::engine::general_purpose::STANDARD.decode(b64).ok()
}
