//! Exercise the rendered Inbox controls with a local request queue.
use super::{Request, Root, scheduled};
use crate::net::{RequestQueue, request_channel};
use crate::ui::inbox::{InboxTab, MENTIONS_KEY};
use gpui::{Entity, TestAppContext, VisualTestContext};
use serde_json::{Value, json};

const SEND_AT: &str = "2026-12-13T06:00:00Z";

fn row(content: &str, flags: u64) -> Value {
    json!({
        "scheduled_message_id":"9", "send_at_timestamp":SEND_AT, "user_id":"1",
        "create_args":{"channel_id":"7","content":content,"flags":flags},
        "message_preview":{"author":{"id":"1","username":"me"},"content":content}
    })
}

fn fixture(app: &mut TestAppContext) -> (Entity<Root>, RequestQueue, &mut VisualTestContext) {
    let (requests, queue) = request_channel();
    let (updates, _) = tokio::sync::mpsc::unbounded_channel();
    let (root, cx) = app.add_window_view(|_, cx| Root::new(requests, updates, cx));
    root.update(cx, |root, cx| {
        let guild = json!({
            "id": "5", "properties":{"name":"Orchid","owner_id":"1"},
            "channels":[{"id":"7","type":0,"name":"general"}],
            "roles":[{"id":"5","name":"@everyone","permissions":"3072"},
                     {"id":"23","name":"Nightlies","color":11029230,"position":1}]
        });
        root.stores.dispatch(
            "READY",
            &json!({
                "user":{"id":"1","username":"me"},"guilds":[guild],"private_channels":[]
            }),
        );
        root.select_home(None);
        root.stores.scheduled_messages.fetch_success(vec![
            scheduled::ScheduledMessageSend::from_value(&row("plan", 4100)).unwrap(),
        ]);
        cx.notify();
    });
    cx.run_until_parked();
    root.update(cx, |root, cx| {
        root.inbox = Some(InboxTab::Scheduled);
        cx.notify();
    });
    cx.run_until_parked();
    (root, queue, cx)
}

fn window_test(test: fn(&mut TestAppContext)) {
    std::thread::Builder::new()
        .stack_size(128 << 20)
        .spawn(move || {
            let mut app = TestAppContext::single();
            test(&mut app);
            app.run_until_parked();
            app.update(|cx| cx.quit());
            app.run_until_parked();
        })
        .unwrap()
        .join()
        .unwrap();
}

fn click(cx: &mut VisualTestContext, id: &'static str) {
    let button = cx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("missing {id}"));
    cx.simulate_click(button.center(), Default::default());
    cx.run_until_parked();
}

fn patches(queue: &mut RequestQueue) -> Vec<Value> {
    let mut bodies = vec![];
    while let Some(request) = queue.try_recv() {
        if let Request::Rest {
            key,
            method,
            route,
            body,
        } = request
            && method == reqwest::Method::PATCH
            && route == "/users/@me/scheduled-messages/9"
        {
            assert_eq!(key.as_deref(), Some("scheduled-update:text:9"));
            bodies.push(body.unwrap());
        }
    }
    bodies
}

#[test]
fn enter_and_save_submit_the_buffer_cancel_keeps_the_original() {
    window_test(|app| {
        let (root, mut queue, cx) = fixture(app);
        let status = cx.debug_bounds("scheduled-status").unwrap();
        assert!(status.bottom() <= cx.debug_bounds("scheduled-edit").unwrap().top());
        click(cx, "scheduled-edit");
        let text = |root: &Root, cx: &gpui::App| {
            root.schedule
                .edit
                .as_ref()
                .unwrap()
                .field
                .read(cx)
                .text()
                .to_owned()
        };
        assert_eq!(root.read_with(cx, text), "@silent plan");
        cx.simulate_keystrokes("ctrl-a");
        cx.simulate_input("cancelled");
        click(cx, "scheduled-edit-cancel");
        assert!(root.read_with(cx, |root, _| root.schedule.edit.is_none()));
        assert!(patches(&mut queue).is_empty());
        click(cx, "scheduled-edit");
        assert_eq!(root.read_with(cx, text), "@silent plan");
        cx.simulate_keystrokes("ctrl-a");
        cx.simulate_input("@silent");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert!(
            patches(&mut queue).is_empty(),
            "the silent prefix alone cannot be sent"
        );
        cx.simulate_keystrokes("ctrl-a");
        cx.simulate_input("@silent revised");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(
            patches(&mut queue),
            [json!({"content":"revised","flags":4100})]
        );
        root.update(cx, |root, cx| {
            assert!(root.schedule.edit.as_ref().unwrap().saving);
            assert!(root.schedule_fetched(
                "scheduled-update:text:9",
                &json!({"ok":false,"body":{"message":"try again"}}),
                cx
            ));
            assert!(!root.schedule.edit.as_ref().unwrap().saving);
        });
        cx.run_until_parked();
        assert_eq!(root.read_with(cx, text), "@silent revised");
        cx.simulate_keystrokes("ctrl-a");
        cx.simulate_input("normal");
        click(cx, "scheduled-edit-save");
        assert_eq!(patches(&mut queue), [json!({"content":"normal","flags":4})]);
        root.update(cx, |root, cx| {
            root.schedule_fetched(
                "scheduled-update:text:9",
                &json!({"ok":true,"body":row("normal",4)}),
                cx,
            );
            assert!(root.schedule.edit.is_none());
            let saved = &root
                .stores
                .scheduled_messages
                .get_scheduled_messages_for_inbox()[&9];
            assert_eq!(saved.create_args.content, "normal");
            assert_eq!(saved.create_args.flags, Some(4));
        });
    });
}

#[test]
fn a_text_or_unrelated_time_response_does_not_unlock_a_pending_time_edit() {
    window_test(|app| {
        let (root, _, cx) = fixture(app);
        root.update_in(cx, |root, window, cx| {
            root.open_update_scheduled_modal(9, SEND_AT, window, cx);
            root.schedule.modal.as_mut().unwrap().submitting = true;
            let failure = json!({"ok":false,"body":{"message":"try again"}});
            for key in ["scheduled-update:text:9", "scheduled-update:time:10"] {
                root.schedule_fetched(key, &failure, cx);
                assert!(root.schedule.modal.as_ref().unwrap().submitting);
            }
            root.schedule_fetched("scheduled-update:time:9", &failure, cx);
            assert!(!root.schedule.modal.as_ref().unwrap().submitting);
        });
    });
}

#[test]
fn inbox_places_the_reply_above_the_avatar_and_uses_the_source_role_color() {
    window_test(|app| {
        let (root, _, cx) = fixture(app);
        root.update(cx,|root,cx| {
            let source=json!({"id":"8","channel_id":"7","content":"original","timestamp":SEND_AT,
                "author":{"id":"1","username":"me"}});
            let message=json!({"id":"10","channel_id":"7","type":19,"content":"thanks <@&23>","timestamp":SEND_AT,
                "author":{"id":"2","username":"someone"},"message_reference":{"message_id":"8","channel_id":"7"},
                "referenced_message":source});
            root.fetched.insert(MENTIONS_KEY.to_owned(),json!([message]));
            root.inbox=Some(InboxTab::Mentions);
            assert!(root.current_guild().is_none());
            root.inbox_message_channel.set(Some(7));
            let role = dc_markdown::Span {kind:dc_markdown::Kind::Role(23),style:Default::default(),text:"<@&23>".into()};
            let rendered = root.piece(&role,gpui::Hsla::default(),16.,400.,22.);
            assert_eq!(rendered.text,"@Nightlies");
            assert_eq!(rendered.color,gpui::Hsla::from(gpui::rgb(11029230)));
            root.inbox_message_channel.set(None);
            cx.notify();
        });
        cx.run_until_parked();
        let preview = cx.debug_bounds("inbox-reply-preview").expect("reply");
        assert!(preview.bottom() <= cx.debug_bounds("inbox-message-header").unwrap().top());
        assert!(preview.bottom() <= cx.debug_bounds("inbox-message-avatar").unwrap().top());
        root.read_with(cx, |root, _| {
            assert!(root.inbox_message_channel.get().is_none())
        });
    });
}

#[test]
fn role_click_uses_the_message_guild_and_only_jump_leaves_the_inbox() {
    window_test(|app| {
        let (root, mut queue, cx) = fixture(app);
        root.update(cx, |root, cx| {
            let message = json!({
                "id":"10", "channel_id":"7", "content":"<@&23> please check this",
                "timestamp":SEND_AT, "author":{"id":"2","username":"someone"}
            });
            root.fetched
                .insert(MENTIONS_KEY.to_owned(), json!([message]));
            root.inbox = Some(InboxTab::Mentions);
            assert!(root.current_guild().is_none());
            cx.notify();
        });
        cx.run_until_parked();

        let body = cx.debug_bounds("inbox-message-body").unwrap();
        let click_text = |cx: &mut VisualTestContext, left| {
            let point = gpui::point(body.left() + gpui::px(left), body.center().y);
            cx.simulate_click(point, Default::default());
            cx.run_until_parked();
        };
        click_text(cx, 125.);
        root.read_with(cx, |root, _| {
            assert_eq!(root.inbox, Some(InboxTab::Mentions));
            assert!(root.role_popout.is_none());
            assert!(root.current_guild().is_none());
        });

        click_text(cx, 22.);
        assert!(cx.debug_bounds("role-popout-card").is_some());
        root.read_with(cx, |root, _| {
            assert_eq!(root.inbox, Some(InboxTab::Mentions));
            assert!(root.role_popout.is_some());
            assert!(root.current_guild().is_none());
        });
        let mut routes = Vec::new();
        while let Some(request) = queue.try_recv() {
            if let Request::Fetch { route, .. } = request {
                routes.push(route);
            }
        }
        assert!(
            routes
                .iter()
                .any(|route| route == "/guilds/5/roles/23/member-ids")
        );
        assert!(
            routes
                .iter()
                .any(|route| route == "/guilds/5/roles/member-counts")
        );

        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        root.read_with(cx, |root, _| {
            assert_eq!(root.inbox, Some(InboxTab::Mentions));
            assert!(root.role_popout.is_none());
        });
        click(cx, "inbox_jump");
        assert!(root.read_with(cx, |root, _| root.inbox.is_none()));
    });
}
