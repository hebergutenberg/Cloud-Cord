//! Draw the picker without a live account or a network task.
use super::{Item, PICKER_WIDTH, Root, Section, SectionIcon, Target};
use crate::net::request_channel;
use gpui::{Focusable, TestAppContext, VisualTestContext, point, px};
use serde_json::json;

const ACTIVE: u64 = 106;
const DM: u64 = 3000;

fn fixture(cx: &mut TestAppContext) -> (gpui::Entity<Root>, &mut VisualTestContext) {
    let (requests, _queue) = request_channel();
    let (updates, _) = tokio::sync::mpsc::unbounded_channel();
    let (root, cx) = cx.add_window_view(|_, cx| Root::new(requests, updates, cx));
    let ids: Vec<_> = (100..116u64).collect();
    let guilds: Vec<_> = ids.iter().map(|&id| {
        json!({
            "id": id.to_string(),
            "properties": {"name": format!("Test server {id}"), "owner_id": if id == ACTIVE { "1" } else { "2" }},
            "roles": [{"id": id.to_string(), "name": "@everyone", "permissions":"3072"}],
            "channels": [{"id": (id + 1000).to_string(), "name":"chat", "type":0}],
            "emojis":[
                {"id": (id * 10).to_string(), "name":"z_joy", "animated":false},
                {"id": (id * 10 + 1).to_string(), "name":"alpha", "animated":false},
                {"id": (id * 10 + 2).to_string(), "name":"disabled", "available":false}
            ]
        })
    }).collect();
    root.update(cx, |root,cx| {
        root.stores.dispatch("READY",&json!({
            "user":{"id":"1", "username":"me", "premium_type":2},
            "guilds":guilds,
            "private_channels":[{"id":DM.to_string(),"type":1,"recipients":[{"id":"3","username":"peer"}]}]
        }));
        let order: Vec<_> = ids.iter().rev().copied().collect();
        root.stores.folders.rebuild(&[], &order, &ids, &[]);
        root.emoji_favorites = Some(vec!["grinning".to_owned()]);
        root.expression_width = PICKER_WIDTH;
        root.select(ACTIVE, Some(ACTIVE+1000));
        cx.notify();
    });
    cx.run_until_parked();
    (root, cx)
}

fn with_window(test: fn(&mut TestAppContext)) {
    std::thread::Builder::new()
        .stack_size(128 << 20)
        .spawn(move || {
            let mut cx = TestAppContext::single();
            test(&mut cx);
            cx.run_until_parked();
            cx.update(|cx| cx.quit());
            cx.run_until_parked();
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn guild_order_search_and_upload_follow_the_target_channel() {
    with_window(|app| {
        let (root, cx) = fixture(app);
        root.read_with(cx, |root, _| {
            assert_eq!(root.picker_upload_guild(Target::Composer), Some(ACTIVE));
            let reaction = Target::Reaction { channel: 1103, message: 1 };
            assert_eq!(root.picker_upload_guild(reaction), None);
            assert_eq!(root.picker_upload_guild(Target::StatusEmoji), None);
            let sections = root.picker_sections_for(Target::Composer,"", super::PickerSort::Default);
            let guilds: Vec<_> = sections.iter().filter_map(|s| match s.icon {
                SectionIcon::Guild(id) => Some(id),
                _ => None,
            }).collect();
            assert_eq!(guilds, [ACTIVE,115,114,113,112,111,110,109,108,107,105,104,103,102,101,100]);
            assert_eq!(sections.last().unwrap().key,"flags");
            let start = sections.iter().position(Section::is_unicode).unwrap();
            assert!(sections[start..].iter().all(Section::is_unicode));
            let first = sections.iter().find(|s| matches!(s.icon, SectionIcon::Guild(_))).unwrap();
            assert_eq!(first.items.iter().map(Item::name).collect::<Vec<_>>(), ["alpha","z_joy"]);
            let reactions = root.picker_sections_for(reaction, "", super::PickerSort::Default);
            assert!(matches!(reactions.iter().find(|s| matches!(s.icon,SectionIcon::Guild(_))).unwrap().icon,SectionIcon::Guild(103)));
            assert!(!reactions.iter().any(|s| s.key == "top_guild_emoji"));
            for query in [":Joy:", "JOY", ":joy"] {
                let results = root.picker_sections_for(Target::Composer, query, super::PickerSort::Default);
                assert_eq!(results[0].items[0].name(),"joy");
            }
            let results = root.picker_sections_for(Target::ForumTagEmoji, "alpha", super::PickerSort::Default);
            assert!(matches!(results[0].items.iter().filter(|item| matches!(item, Item::Custom { .. })).collect::<Vec<_>>().as_slice(),
                [Item::Custom {id, ..}] if *id == ACTIVE * 10 + 1));
        });
    });
}

#[test]
fn the_shortcut_clears_search_and_keyboard_selection_stays_in_unicode() {
    with_window(|app| {
        let (root, cx) = fixture(app);
        root.update_in(cx, |root, window, cx| {
            root.open_picker(Target::Composer, point(px(750.), px(620.)), window, cx);
        });
        cx.run_until_parked();
        let upload = cx.debug_bounds("picker-upload").expect("server upload");
        let search = cx.debug_bounds("picker-search").unwrap();
        assert!(upload.bottom() <= search.top());
        cx.simulate_input(":joy:");
        cx.run_until_parked();
        root.read_with(cx, |root, _| {
            let picker = root.picker.as_ref().unwrap();
            assert!(picker.searching());
            assert_eq!(picker.highlighted().unwrap().name(), "joy");
        });
        let shortcut = cx
            .debug_bounds("picker-unicode-shortcut")
            .expect("long rail shortcut");
        cx.simulate_click(shortcut.center(), Default::default());
        cx.run_until_parked();
        root.update(cx, |root, cx| {
            let picker = root.picker.as_ref().unwrap();
            assert!(!picker.searching());
            assert!(picker.search.read(cx).text().is_empty());
            let people = picker
                .sections
                .iter()
                .position(Section::is_unicode)
                .unwrap();
            assert_eq!(picker.hovered, Some((people, 0)));
            assert_eq!(picker.highlighted().unwrap().name(), "grinning");
            assert!(root.emoji_grid_key("right", false, cx));
            assert_eq!(root.picker.as_ref().unwrap().hovered, Some((people, 1)));
            root.toggle_section("people");
            root.jump_to_section(people, cx);
            assert!(!root.picker.as_ref().unwrap().collapsed.contains("people"));
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("picker-unicode-shortcut").is_none());
        root.update_in(cx, |root, window, cx| {
            root.picker = None;
            root.select_home(Some(DM));
            root.open_picker(Target::Composer, point(px(750.), px(620.)), window, cx);
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("picker-upload").is_none());
        cx.update(|window, cx| {
            let picker = root.read(cx).picker.as_ref().expect("DM picker");
            assert!(
                picker.search_handle(cx).is_focused(window),
                "DM focus request took the picker search focus"
            );
        });
        cx.simulate_input("alpha");
        cx.run_until_parked();
        let clear = cx.debug_bounds("picker-clear-search").unwrap();
        cx.simulate_click(clear.center(), Default::default());
        cx.run_until_parked();
        cx.update(|window, cx| {
            let picker = root.read(cx).picker.as_ref().unwrap();
            assert!(picker.search.read(cx).text().is_empty());
            assert!(picker.search.read(cx).focus_handle(cx).is_focused(window));
        });
    });
}

#[test]
fn sorting_keeps_the_picker_open_and_custom_images_load_on_demand() {
    use super::PickerSort;
    use crate::ui::context_menu::{Act, Target as Menu};
    with_window(|app| {
        let (root, cx) = fixture(app);
        root.update_in(cx, |root, window, cx| {
            root.emoji_used
                .push(((ACTIVE * 10).to_string(), super::now_ms()));
            root.open_picker(Target::Composer, point(px(750.), px(620.)), window, cx);
        });
        cx.run_until_parked();
        let button = cx.debug_bounds("picker-sort").expect("sort button");
        cx.simulate_click(button.center(), Default::default());
        cx.run_until_parked();
        root.update_in(cx, |root, window, cx| {
            let menu = root.context.open.as_ref().expect("sort menu");
            assert!(matches!(menu.target, Menu::PickerSort));
            assert_eq!(menu.items.len(), 5);
            root.close_context_menu(cx);
            root.run_context(
                Act::SortEmoji(PickerSort::Recent),
                Menu::PickerSort,
                window,
                cx,
            );
            let picker = root.picker.as_ref().unwrap();
            let active = picker
                .sections
                .iter()
                .find(|s| matches!(s.icon, SectionIcon::Guild(ACTIVE)))
                .unwrap();
            assert_eq!(active.items[0].name(), "z_joy");
            let last = picker
                .sections
                .iter()
                .position(|s| matches!(s.icon, SectionIcon::Guild(100)))
                .unwrap();
            assert!(
                !root.requested.contains("custom:1000"),
                "off-screen server was fetched eagerly"
            );
            root.jump_to_section(last, cx);
            cx.notify();
        });
        cx.run_until_parked();
        root.read_with(cx, |root, _| {
            assert!(root.requested.contains("custom:1000"))
        });
    });
}

#[test]
fn alt_click_toggles_favorites_without_selecting_or_scrolling() {
    with_window(|app| {
        let (root, cx) = fixture(app);
        root.update_in(cx, |root, window, cx| {
            root.emoji_favorites = Some(vec![]);
            root.open_picker(Target::Composer, point(px(750.), px(620.)), window, cx);
            let people = root
                .picker
                .as_ref()
                .unwrap()
                .sections
                .iter()
                .position(Section::is_unicode)
                .unwrap();
            root.jump_to_section(people, cx);
        });
        cx.run_until_parked();
        for favorite in [true, false] {
            let cell = cx
                .debug_bounds("picker-highlighted-cell")
                .expect("grinning");
            cx.simulate_click(
                cell.center(),
                gpui::Modifiers {
                    alt: true,
                    ..Default::default()
                },
            );
            cx.run_until_parked();
            root.read_with(cx, |root,cx| {
                let picker = root.picker.as_ref().expect("Alt-click leaves the picker open");
                assert_eq!(picker.highlighted().unwrap().name(),"grinning");
                assert_eq!(root.emoji_favorited("grinning"),Some(favorite));
                assert!(root.composer.read(cx).text().is_empty());
                let top = picker.list.logical_scroll_top().item_ix;
                assert!(matches!(picker.rows[top], super::Row::Heading(ix) if picker.sections[ix].key=="people"));
            });
            assert_eq!(cx.debug_bounds("picker-favorite-star").is_some(), favorite);
        }
    });
}

#[test]
fn locked_server_preview_keeps_hidden_cells_out_of_the_grid() {
    with_window(|app| {
        let (root, cx) = fixture(app);
        let section = root.update_in(cx, |root, window, cx| {
            root.stores.account.premium_type = None;
            let guild = root.stores.guilds.iter_mut().find(|g| g.id == 115).unwrap();
            guild.emojis = (0..54)
                .map(|i| dc_state::GuildEmoji {
                    id: 10000 + i,
                    name: format!("example_{i:02}"),
                    animated: false,
                    available: true,
                })
                .collect();
            root.open_picker(
                Target::Reaction {
                    channel: ACTIVE + 1000,
                    message: 2000,
                },
                point(px(750.), px(620.)),
                window,
                cx,
            );
            let index = root
                .picker
                .as_ref()
                .unwrap()
                .sections
                .iter()
                .position(|s| s.key == "guild:115")
                .unwrap();
            root.jump_to_section(index, cx);
            index
        });
        cx.run_until_parked();
        root.update(cx, |root, cx| {
            let picker = root.picker.as_mut().unwrap();
            let entry = &picker.sections[section];
            assert_eq!(entry.grid_len(9), 27);
            assert_eq!(entry.visible_items(9).len(), 26);
            assert_eq!(entry.preview_expanded(18), None);
            assert!(!root.requested.contains("custom:10026"));
            picker.hovered = Some((section, 25));
            assert!(root.emoji_grid_key("right", false, cx));
            let picker = root.picker.as_ref().unwrap();
            assert_eq!(picker.highlighted_preview(), Some((section, false)));
            assert_eq!(picker.highlighted(), None);
        });
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        root.update(cx, |root, cx| {
            let picker = root.picker.as_ref().unwrap();
            assert_eq!(picker.sections[section].grid_len(9), 55);
            assert_eq!(picker.highlighted().unwrap().name(), "example_26");
            assert!(picker.inline_nitro_upsell.is_none());
            root.refresh_open_picker(cx);
            let picker = root.picker.as_mut().unwrap();
            assert_eq!(picker.sections[section].preview_expanded(9), Some(true));
            picker.hovered = Some((section, 54));
            assert_eq!(picker.highlighted_preview(), Some((section, true)));
            picker.toggle_preview(section);
            cx.notify();
        });
        cx.run_until_parked();
        let more = cx.debug_bounds("picker-preview").expect("View all button");
        cx.simulate_click(more.center(), Default::default());
        cx.run_until_parked();
        root.read_with(cx, |root, _| {
            let picker = root.picker.as_ref().unwrap();
            assert_eq!(picker.sections[section].preview_expanded(9), Some(true));
        });
    });
}

#[test]
fn reaction_locks_use_the_message_channel_and_move_disabled_matches_last() {
    with_window(|app| {
        let (root, cx) = fixture(app);
        root.update(cx, |root, _| {
            let target = Target::Reaction {
                channel: 1103,
                message: 1,
            };
            let locks = root.picker_locks(target, None);
            assert!(!locks(1030, false));
            assert!(
                locks(ACTIVE * 10, false),
                "USE_EXTERNAL_EMOJIS is missing in the target"
            );
            assert!(!root.picker_locks(Target::Composer, None)(1030, false));
            root.stores.account.premium_type = None;
            let guild = root.stores.guilds.iter_mut().find(|g| g.id == 103).unwrap();
            guild.emojis[1].animated = true;
            let sections = root.picker_sections_for(target, "", super::PickerSort::Alphabetical);
            let local = sections.iter().find(|s| s.key == "guild:103").unwrap();
            assert_eq!(
                local.items.iter().map(Item::name).collect::<Vec<_>>(),
                ["z_joy", "alpha"]
            );
            assert!(!local.locked(0));
            assert!(local.locked(1));
            let results = root.picker_sections_for(target, "joy", super::PickerSort::Default);
            assert_eq!(results[0].items[0].name(), "joy");
            // Unicode prefix matches (joy_cat, joystick) outrank a substring (z_joy).
            let results = &results[0];
            let local = results
                .items
                .iter()
                .position(|item| matches!(item, Item::Custom { id: 1030, .. }))
                .unwrap();
            assert!(
                results.items[..local]
                    .iter()
                    .any(|item| item.name() == "joy_cat")
            );
            assert!(
                results.items[..local]
                    .iter()
                    .all(|item| matches!(item, Item::Unicode(_)))
            );
            assert!(!results.locked(local));
            assert!(local + 1 < results.items.len());
            for index in local + 1..results.items.len() {
                assert!(matches!(results.items[index], Item::Custom { .. }));
                assert!(results.locked(index));
            }
        });
    });
}
