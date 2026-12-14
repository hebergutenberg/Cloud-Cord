//! Channels & Roles (`nb` of module 624186): the tab bar over its two tabs (TabBar 761508 `type: "top"`,
//! `look: "brand"`, CSS `516580` and `675498`) and the Customize tab (`nj`, `nf`, `nN` and the empty page, CSS
//! `891927`).
use super::super::onboarding_prompts::{self, Prompt};
use super::super::{Root, color};
use crate::parity::Parity;
use dc_state::{ChannelKind, Guild, Id, permissions};
use gpui::{
    AnyElement, Context, DevicePixels, FontWeight, IntoElement, SharedString, SvgSize, div, img,
    prelude::*, px, size,
};
use std::sync::Arc;

/// `qC` of module 539916.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::ui) enum Section {
    #[default]
    Customize,
    Browse,
}

/// `promptOptions_pHGfKY`: two columns, three from 1672px of viewport width and four from 2000px.
pub(super) fn option_columns(viewport_width: f32) -> u16 {
    if viewport_width >= 2000. {
        4
    } else if viewport_width >= 1672. {
        3
    } else {
        2
    }
}

/// The empty page's art (`nd` of 624186): 120 by 80, drawn three times over for sharp edges.
const EMPTY_ART_SCALE: i32 = 3;

fn empty_art_svg(background: &str, foreground: &str) -> String {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="80" viewBox="0 0 120 80" fill="none"><circle cx="60" cy="40" r="32" fill="{background}"/><path d="M75.0832 29.8546L75.0835 29.8548C75.1362 29.884 75.1683 29.9391 75.1683 29.9983C75.1683 30.5369 75.1197 37.4409 73.0784 44.1629C71.005 50.9907 67.1615 56.8317 60.0016 56.8317C52.8418 56.8317 48.9982 50.9907 46.9248 44.1629C44.8836 37.4409 44.835 30.5369 44.835 29.9983C44.835 29.9391 44.8671 29.884 44.9197 29.8548L44.9201 29.8546L59.919 21.5218C59.9191 21.5218 59.9193 21.5217 59.9194 21.5216C59.9718 21.4928 60.0316 21.4928 60.0839 21.5217C60.084 21.5217 60.0842 21.5218 60.0843 21.5218L75.0832 29.8546ZM52.2516 46.6667V48.1667H53.7516H66.2516H67.7516V46.6667C67.7516 44.43 67.0409 42.4584 65.6254 41.0429C64.7687 40.1861 63.7082 39.5876 62.5086 39.2485C64.3809 38.3237 65.6683 36.3949 65.6683 34.165C65.6683 31.0349 63.1317 28.4983 60.0016 28.4983C56.8715 28.4983 54.335 31.0349 54.335 34.165C54.335 36.3949 55.6224 38.3237 57.4947 39.2485C56.295 39.5876 55.2346 40.1861 54.3778 41.0429C52.9623 42.4584 52.2516 44.43 52.2516 46.6667Z" fill="{foreground}" stroke="{foreground}" stroke-width="3"/><path d="M103.67 1.80634C103.67 0.808724 102.862 0 101.864 0C100.866 0 100.058 0.808724 100.058 1.80634V3.64278C100.058 4.64039 100.866 5.44911 101.864 5.44911C102.862 5.44911 103.67 4.64039 103.67 3.64278V1.80634Z" fill="#58F287"/><path d="M103.67 16.3574C103.67 15.3597 102.862 14.551 101.864 14.551C100.866 14.551 100.058 15.3597 100.058 16.3574V18.1938C100.058 19.1914 100.866 20.0001 101.864 20.0001C102.862 20.0001 103.67 19.1914 103.67 18.1938V16.3574Z" fill="#58F287"/><path d="M110.194 11.8412C111.191 11.8412 112 11.0325 112 10.0349C112 9.03724 111.191 8.22852 110.194 8.22852H108.357C107.36 8.22852 106.551 9.03724 106.551 10.0349C106.551 11.0325 107.36 11.8412 108.357 11.8412H110.194Z" fill="#58F287"/><path d="M95.6429 11.7413C96.6405 11.7413 97.4492 10.9326 97.4492 9.935C97.4492 8.93739 96.6405 8.12866 95.6429 8.12866H93.8064C92.8088 8.12866 92.0001 8.93739 92.0001 9.935C92.0001 10.9326 92.8088 11.7413 93.8064 11.7413H95.6429Z" fill="#58F287"/><path d="M19.1501 74.4573L23.3147 73.0684C23.5192 72.9747 23.6925 72.8241 23.814 72.6347C23.9354 72.4454 24 72.225 24 72C24 71.775 23.9354 71.5546 23.814 71.3653C23.6925 71.1759 23.5192 71.0253 23.3147 70.9316L19.1501 69.5427C18.8657 69.4142 18.6378 69.1862 18.5094 68.9016L17.0145 64.7348C16.9442 64.521 16.8083 64.3349 16.6262 64.203C16.444 64.071 16.2249 64 16 64C15.7751 64 15.556 64.071 15.3738 64.203C15.1917 64.3349 15.0558 64.521 14.9855 64.7348L13.4906 68.9016C13.3622 69.1862 13.1343 69.4142 12.8499 69.5427L8.68528 70.9316C8.4808 71.0253 8.30752 71.1759 8.18604 71.3653C8.06457 71.5546 8 71.775 8 72C8 72.225 8.06457 72.4454 8.18604 72.6347C8.30752 72.8241 8.4808 72.9747 8.68528 73.0684L12.8499 74.4573C13.0011 74.5032 13.1387 74.5858 13.2505 74.6976C13.3622 74.8094 13.4447 74.9471 13.4906 75.0984L14.9855 79.2652C15.0558 79.479 15.1917 79.6651 15.3738 79.797C15.556 79.929 15.7751 80 16 80C16.2249 80 16.444 79.929 16.6262 79.797C16.8083 79.6651 16.9442 79.479 17.0145 79.2652L18.5094 75.0984C18.5553 74.9471 18.6378 74.8094 18.7495 74.6976C18.8613 74.5858 18.9989 74.5032 19.1501 74.4573Z" fill="#FFD01A"/></svg>"##
    )
}

fn css_hex(name: &str) -> String {
    let rgba = color(name);
    let byte = |value: f32| (value.clamp(0., 1.) * 255.).round() as u8;
    format!(
        "#{:02x}{:02x}{:02x}",
        byte(rgba.r),
        byte(rgba.g),
        byte(rgba.b)
    )
}

/// The empty page's art for one pair of colours, rasterized once off the UI thread.
struct EmptyArt;

impl gpui::Asset for EmptyArt {
    type Source = (String, String);
    type Output = Option<Arc<gpui::RenderImage>>;

    fn load(
        source: Self::Source,
        cx: &mut gpui::App,
    ) -> impl std::future::Future<Output = Self::Output> + Send + 'static {
        let renderer = cx.svg_renderer();
        async move {
            let svg = empty_art_svg(&source.0, &source.1);
            let parsed = renderer.parse_svg(svg.as_bytes()).ok()?;
            renderer
                .render_parsed(
                    &parsed,
                    SvgSize::ExactSize(size(
                        DevicePixels(120 * EMPTY_ART_SCALE),
                        DevicePixels(80 * EMPTY_ART_SCALE),
                    )),
                )
                .ok()
        }
    }
}

/// `hV` of module 812993: 16px wide under 10, 22px under 100, 30px beyond.
fn number_badge_width(count: usize) -> f32 {
    if count < 10 {
        16.
    } else if count < 100 {
        22.
    } else {
        30.
    }
}

/// `u` of module 812993: the count, or thousands as `Nk+` (at most `9k+`).
pub(in crate::ui) fn number_badge_text(count: usize) -> String {
    if count < 1000 {
        count.to_string()
    } else {
        format!("{}k+", (count / 1000).min(9))
    }
}

impl Root {
    /// `nb`'s tab bar: Customize, then Browse Channels with the NEW badge while a new channel waits or the channel
    /// count otherwise. Items are `body-sm/semibold` (14px), 14px lines over 16px of padding, `--text-subtle`,
    /// `--text-strong` under the pointer and `--text-brand` while chosen, underlined (2px, `--text-brand`) while
    /// chosen or under the pointer; `tabBar_xTP3zy` puts them 24px apart (plus the TabBar's own 24px between
    /// items) over a 2px `--border-subtle` line, 32px in from the sides and the top.
    pub(super) fn channels_roles_tabs(
        &self,
        guild: &Guild,
        section: Section,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let new_channel = guild.channels.iter().any(|channel| {
            self.is_new_channel(channel) && self.can_in_channel(channel, permissions::VIEW_CHANNEL)
        });
        let count = guild
            .channels
            .iter()
            .filter(|channel| {
                channel.kind != ChannelKind::Category
                    && !channel.is_obfuscated()
                    && self.can_in_channel(channel, permissions::VIEW_CHANNEL)
            })
            .count();
        let item = |which: Section, first: bool, cx: &mut Context<Self>| {
            let chosen = which == section;
            let group = SharedString::from(format!("channels-roles-tab-{which:?}"));
            div()
                .id(group.clone())
                .group(group.clone())
                .relative()
                .flex()
                .items_center()
                .gap(px(8.))
                .pb(px(16.))
                .mb(px(-1.))
                .when(!first, |this| this.ml(px(24.)))
                .flex_none()
                .text_size(px(14.))
                .line_height(px(14.))
                .font_weight(FontWeight(600.))
                .text_color(color(if chosen {
                    "--text-brand"
                } else {
                    "--text-subtle"
                }))
                .hover(|style| style.text_color(color("--text-strong")))
                .when(!chosen, |this| this.cursor_pointer())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(browser) = this.channel_browser.as_mut() {
                        browser.section = which;
                    }
                    cx.notify();
                }))
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(px(2.))
                        .rounded_t(px(2.))
                        .when(chosen, |bar| bar.bg(color("--text-brand")))
                        .group_hover(group, |style| style.bg(color("--text-brand"))),
                )
        };
        let customize = item(Section::Customize, true, cx).child(dc_intl::t("H2cICW"));
        let browse = item(Section::Browse, false, cx)
            .child(dc_intl::t("et6wav"))
            .child(if new_channel {
                super::super::settings::new_badge().into_any_element()
            } else {
                div()
                    .flex_none()
                    .h(px(16.))
                    .min_w(px(16.))
                    .w(px(number_badge_width(count)))
                    .rounded_full()
                    .bg(color("--badge-secondary-background"))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--badge-secondary-text"))
                    .child(number_badge_text(count))
                    .into_any_element()
            });
        div()
            .parity("channels-roles-tabs")
            .flex_none()
            .mx(px(32.))
            .mt(px(32.))
            .flex()
            .flex_row()
            .gap(px(24.))
            .border_b(px(2.))
            .border_color(color("--border-subtle"))
            .child(customize)
            .child(browse)
            .into_any_element()
    }

    /// The Customize tab (`nj`): the empty page while the server has no enabled prompt, otherwise the new prompts and
    /// those with new answers under "New Options", then the others under "Customization Questions", then the
    /// connections.
    pub(super) fn customize_tab(
        &self,
        guild: &Guild,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(browser) = self.channel_browser.as_ref() else {
            return div().into_any_element();
        };
        let entry = self.onboarding_prompts.guilds.get(&guild.id);
        let prompts = entry.map_or(&[][..], |entry| entry.enabled_prompts());
        if prompts.is_empty() {
            return self.customize_empty(cx);
        }
        let columns = option_columns(f32::from(window.viewport_size().width));
        let sections = onboarding_prompts::sections(prompts);
        let mut body = div()
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .pr(px(16.));
        let heading = |text: String| {
            div()
                .text_size(px(16.))
                .line_height(px(20.))
                .font_weight(FontWeight(600.))
                .text_color(color("--text-strong"))
                .child(text)
        };
        if !sections.new_prompts.is_empty() || !sections.new_answers.is_empty() {
            let count = sections.new_prompts.len() + sections.new_answers_count;
            body = body.child(div().child(heading(dc_intl::format(
                "iB5Gqe",
                &[("count", dc_intl::Arg::Num(count as f64))],
            ))));
            for prompt in sections.new_prompts.iter().chain(&sections.new_answers) {
                body = body.child(self.customize_prompt(guild, prompt, columns, cx));
            }
            // `sectionSeparator_pHGfKY`.
            body = body.child(div().min_h(px(1.)).my(px(16.)).bg(color("--border-subtle")));
        }
        if !sections.rest.is_empty() {
            body = body.child(
                div()
                    .child(heading(dc_intl::format(
                        "8IV8K9",
                        &[("count", dc_intl::Arg::Num(sections.rest.len() as f64))],
                    )))
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(color("--text-muted"))
                            .child(dc_intl::t("Ecz7T9")),
                    ),
            );
            for prompt in &sections.rest {
                body = body.child(self.customize_prompt(guild, prompt, columns, cx));
            }
        }
        if let Some(cards) = self.onboarding_connection_cards(guild.id, cx) {
            // `nN`: the connection cards in a prompt card of their own.
            body = body.child(
                prompt_card()
                    .child(heading(dc_intl::t("eDVMrA").to_owned()))
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(color("--text-muted"))
                            .child(dc_intl::t("BozOXu")),
                    )
                    .child(div().flex().flex_col().gap(px(8.)).children(cards)),
            );
        }
        // `pageBody_pHGfKY:after`: a 4px strip closes the column.
        body = body.child(div().flex_none().h(px(4.)));
        // GAP: the "My Profile" card (`nA`, from 1344px of viewport width) is not drawn.
        div()
            .relative()
            .flex_1()
            .min_h(px(0.))
            .child(
                div()
                    .id("channels-roles-customize")
                    .parity("channels-roles-customize")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&browser.customize_scroll)
                    .pt(px(32.))
                    .px(px(32.))
                    .child(div().flex().flex_row().gap(px(16.)).child(body)),
            )
            .child(super::super::settings::auto_scrollbar(
                browser.customize_scroll.clone(),
            ))
            .into_any_element()
    }

    /// `nf` (and `np`, see below): one prompt in its card.
    fn customize_prompt(
        &self,
        guild: &Guild,
        prompt: &Prompt,
        columns: u16,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(browser) = self.channel_browser.as_ref() else {
            return div().into_any_element();
        };
        let entry = self.onboarding_prompts.guilds.get(&guild.id);
        let answered = entry.map_or_else(Vec::new, |entry| entry.responses_for_prompt(prompt.id));
        let picked = browser.picked.get(&prompt.id).cloned().unwrap_or_default();
        let refused = browser.refused.contains(&prompt.id);
        let guild_id = guild.id;
        let prompt_id = prompt.id;
        // `np`: a DROPDOWN prompt has the combobox of module 839447 (`canBeNew: !isNew`) where `nf` has the options.
        let grid: AnyElement = if prompt.kind == onboarding_prompts::DROPDOWN {
            self.onboarding_question_dropdown(
                format!("customize-dropdown:{prompt_id}"),
                prompt,
                &answered,
                !prompt.is_new,
                std::rc::Rc::new(move |this, option, selected, cx| {
                    this.customize_option_selected(guild_id, prompt_id, option, selected, cx)
                }),
                cx,
            )
        } else {
            let rows = prompt.options.len().div_ceil(columns as usize).max(1) as u16;
            let mut grid = div().grid().grid_cols(columns).grid_rows(rows).gap(px(8.));
            for option in &prompt.options {
                let option_id = option.id;
                grid = grid.child(self.onboarding_option_button(
                    option,
                    answered.contains(&option.id),
                    !prompt.is_new,
                    move |this, selected, cx| {
                        this.customize_option_selected(guild_id, prompt_id, option_id, selected, cx)
                    },
                    cx,
                ));
            }
            grid.into_any_element()
        };
        let help = self.onboarding_help_runs(guild, prompt, &picked);
        prompt_card()
            .when(prompt.is_new, |card| {
                card.child(
                    div()
                        .absolute()
                        .top(px(-10.))
                        .right(px(-10.))
                        .flex()
                        .child(super::super::settings::new_badge()),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .text_size(px(16.))
                    .line_height(px(20.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-strong"))
                    .child(prompt.title.clone())
                    .when(prompt.required, |title| {
                        // `required_pHGfKY`, underlined (`error_pHGfKY`) after a refused removal.
                        title.child(
                            div()
                                .ml(px(4.))
                                .text_color(color("--text-feedback-critical"))
                                .when(refused, |star| {
                                    star.underline()
                                        .text_decoration_color(color("--text-feedback-critical"))
                                })
                                .child("*"),
                        )
                    }),
            )
            .child(grid)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(4.))
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(color("--text-muted"))
                    .children(help.into_iter().filter_map(|(text, item)| {
                        let text = text.trim().to_owned();
                        (!text.is_empty()).then(|| {
                            div()
                                .when(item, |run| {
                                    run.font_weight(FontWeight(500.))
                                        .text_color(color("--text-strong"))
                                })
                                .child(text)
                        })
                    })),
            )
            .into_any_element()
    }

    /// `nf`'s `onSelect`, then `handleSelectOption` (`nl`).
    fn customize_option_selected(
        &mut self,
        guild: Id,
        prompt: Id,
        option: Id,
        selected: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.onboarding_prompts.guilds.get(&guild) else {
            return;
        };
        let Some(found) = entry.prompt(prompt) else {
            return;
        };
        let answered = entry.responses_for_prompt(prompt);
        let refused = onboarding_prompts::deselect_refused(found, &answered, selected);
        let siblings: Vec<Id> = found.options.iter().map(|known| known.id).collect();
        let single = found.single_select;
        if let Some(browser) = self.channel_browser.as_mut() {
            if refused {
                browser.refused.insert(prompt);
                cx.notify();
                return;
            }
            let picked = browser.picked.entry(prompt).or_default();
            if single && selected {
                picked.retain(|id| !siblings.contains(id));
            }
            if selected {
                if !picked.contains(&option) {
                    picked.push(option);
                }
            } else {
                picked.retain(|id| *id != option);
            }
            browser.refused.remove(&prompt);
        }
        self.select_onboarding_option(guild, prompt, option, selected, cx);
    }

    /// The empty page: the art, "There are no customization options yet." and the way to Browse Channels.
    fn customize_empty(&self, cx: &mut Context<Self>) -> AnyElement {
        let dark = super::super::theme() != dc_tokens::Theme::Light;
        let (foreground, background) = if dark {
            (css_hex("--primary-300"), css_hex("--primary-700"))
        } else {
            (css_hex("--primary-500"), css_hex("--primary-230"))
        };
        let art = img(move |window: &mut gpui::Window, cx: &mut gpui::App| {
            window
                .use_asset::<EmptyArt>(&(background.clone(), foreground.clone()), cx)
                .flatten()
                .map(Ok)
        })
        .w(px(120.))
        .h(px(80.));
        let runs = dc_intl::format_runs("jH+ktB", &[]);
        let line = div()
            .flex()
            .flex_wrap()
            .text_size(px(14.))
            .line_height(px(18.))
            .font_weight(FontWeight(500.))
            .text_color(color("--text-default"))
            .children(runs.into_iter().enumerate().map(|(index, (text, tag))| {
                if tag.as_deref() == Some("$link") {
                    div()
                        .id(("channels-roles-empty-link", index))
                        .text_color(color("--text-link"))
                        .cursor_pointer()
                        .hover(|style| style.underline())
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(browser) = this.channel_browser.as_mut() {
                                browser.section = Section::Browse;
                            }
                            cx.notify();
                        }))
                        .child(text)
                        .into_any_element()
                } else {
                    div().child(text).into_any_element()
                }
            }));
        div()
            .parity("channels-roles-empty")
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .justify_center()
            .bg(color("--home-background"))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .child(div().mb(px(16.)).child(art))
                    .child(
                        div()
                            .mb(px(4.))
                            .text_size(px(16.))
                            .line_height(px(20.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--text-default"))
                            .child(dc_intl::t("leKHQz")),
                    )
                    .child(line),
            )
            .into_any_element()
    }

    /// Mount and unmount of the Customize tab (`nj`'s effects): showing it fetches the prompts when they are an hour
    /// old or were never fetched (817818 `jx`); leaving it saves the answers and the seen marks (the debounced
    /// `updateOnboardingResponses`). GAP: the `GUILD_ONBOARDING_QUESTION` read-state ack that goes with leaving is not
    /// sent.
    pub(in crate::ui) fn customize_frame(&mut self, cx: &mut Context<Self>) {
        let shown = self
            .current_guild()
            .filter(|guild| {
                self.channel_browser_open
                    && super::has_prompts(guild)
                    && self.has_channel_browser()
                    && !self.onboarding_flow_active()
            })
            .map(|guild| guild.id)
            .filter(|guild| {
                self.channel_browser.as_ref().is_some_and(|browser| {
                    browser.guild == *guild && browser.section == Section::Customize
                })
            });
        if shown == self.onboarding_prompts.mounted {
            return;
        }
        if let Some(left) = self.onboarding_prompts.mounted.take() {
            self.schedule_onboarding_save(left, cx);
        }
        if let Some(guild) = shown {
            if let Some(browser) = self.channel_browser.as_mut() {
                browser.picked.clear();
                browser.refused.clear();
            }
            self.fetch_onboarding_prompts(guild);
        }
        self.onboarding_prompts.mounted = shown;
    }
}

/// `prompt_pHGfKY`: `--background-surface-high`, a 1px `--border-subtle` edge, `--radius-sm` corners, a 16px gap
/// and padding.
fn prompt_card() -> gpui::Div {
    div()
        .relative()
        .flex()
        .flex_col()
        .gap(px(16.))
        .p(px(16.))
        .rounded(px(8.))
        .border_1()
        .border_color(color("--border-subtle"))
        .bg(color("--background-surface-high"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn option_columns_follow_the_media_queries() {
        assert_eq!(option_columns(1280.), 2);
        assert_eq!(option_columns(1671.), 2);
        assert_eq!(option_columns(1672.), 3);
        assert_eq!(option_columns(1999.), 3);
        assert_eq!(option_columns(2000.), 4);
    }

    #[test]
    fn number_badge_sizes_and_text() {
        assert_eq!(number_badge_width(9), 16.);
        assert_eq!(number_badge_width(10), 22.);
        assert_eq!(number_badge_width(100), 30.);
        assert_eq!(number_badge_text(999), "999");
        assert_eq!(number_badge_text(12_345), "9k+");
        assert_eq!(number_badge_text(2_500), "2k+");
    }

    #[test]
    fn the_empty_art_parses() {
        let renderer = gpui::SvgRenderer::new(Arc::new(()));
        assert!(
            renderer
                .parse_svg(empty_art_svg("#111111", "#eeeeee").as_bytes())
                .is_ok()
        );
    }

    #[test]
    fn the_strings_exist() {
        for key in [
            "H2cICW", "et6wav", "iB5Gqe", "8IV8K9", "Ecz7T9", "leKHQz", "jH+ktB", "eDVMrA",
            "BozOXu",
        ] {
            assert!(dc_intl::has_key(key), "{key}");
        }
    }
}
