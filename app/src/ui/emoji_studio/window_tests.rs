//! A synthetic, offline upload, re-edit and replacement in a GPUI window.
use super::*;
use crate::net::RequestQueue;
use base64::Engine;
use gpui::{TestAppContext, VisualTestContext};
use serde_json::json;

fn synthetic_source() -> Vec<u8> {
    let image = RgbaImage::from_fn(512, 256, |x, _| {
        if x < 128 {
            image::Rgba([255, 0, 0, 255])
        } else if x < 384 {
            image::Rgba([0, 128, 0, 255])
        } else {
            image::Rgba([0, 0, 255, 255])
        }
    });
    let mut bytes = Vec::new();
    DynamicImage::ImageRgba8(image)
        .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
        .unwrap();
    bytes
}

fn next_request(queue: &mut RequestQueue, method: reqwest::Method, path: &str) -> (String, Value) {
    while let Some(request) = queue.try_recv() {
        if let Request::Rest {
            key: Some(key),
            method: actual,
            route,
            body,
        } = request
            && key.starts_with(STUDIO_UPLOAD_PREFIX)
        {
            assert_eq!(actual, method);
            assert_eq!(route, path);
            return (key, body.unwrap());
        }
    }
    panic!("Missing {method} {path}");
}

fn no_studio_writes(queue: &mut RequestQueue) {
    while let Some(request) = queue.try_recv() {
        assert!(!matches!(request, Request::Rest { key: Some(key), .. }
            if key.starts_with(STUDIO_UPLOAD_PREFIX)));
    }
}

fn pixels(body: &Value) -> RgbaImage {
    let data = body["image"]
        .as_str()
        .unwrap()
        .strip_prefix("data:image/png;base64,")
        .unwrap();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .unwrap();
    image::load_from_memory(&bytes).unwrap().to_rgba8()
}

fn finish(cx: &mut VisualTestContext) {
    let button = cx.debug_bounds("emoji-studio-finish").unwrap();
    cx.simulate_click(button.center(), Default::default());
    cx.run_until_parked();
}

fn receive(root: &Entity<Root>, cx: &mut VisualTestContext, key: &str, answer: Value) {
    root.update(cx, |root, cx| {
        root.fetched.insert(key.to_owned(), answer);
        root.emoji_studio_fetched(key, cx);
    });
    cx.run_until_parked();
}

#[test]
fn finish_uses_the_latest_crop_and_recovers_the_original_across_replacements() {
    std::thread::Builder::new()
        .stack_size(128 << 20)
        .spawn(exercise_studio)
        .unwrap()
        .join()
        .unwrap();
}

fn exercise_studio() {
    let mut app = TestAppContext::single();
    let (requests, mut queue) = crate::net::request_channel();
    let (updates, _) = tokio::sync::mpsc::unbounded_channel();
    let (root, cx) = app.add_window_view(|_, cx| Root::new(requests, updates, cx));
    let original = synthetic_source();
    root.update(cx, |root, cx| {
        let guild = json!({
            "id": "7", "properties":{"name":"Orchid","owner_id":"1"},
            "channels":[], "roles":[{"id":"7","name":"@everyone","permissions":"8"}]
        });
        root.stores.dispatch(
            "READY",
            &json!({
                "user":{"id":"1","username":"me"},"guilds":[guild],"private_channels":[]
            }),
        );
        root.open_emoji_studio_bytes(Some(7), "flower.png".into(), original.clone(), cx);
    });
    cx.run_until_parked();
    finish(cx);
    let (first, body) = next_request(&mut queue, reqwest::Method::POST, "/guilds/7/emojis");
    assert_eq!(body["name"], "flower");
    let initial = pixels(&body);
    assert_eq!(initial.dimensions(), (128, 128));
    assert_eq!(initial.get_pixel(10, 64).0, [0, 128, 0, 255]);
    receive(
        &root,
        cx,
        &first,
        json!({"ok":true,"body":{"id":"81","name":"flower"}}),
    );
    no_studio_writes(&mut queue);

    root.update(cx, |root, cx| {
        // The slot count from a stale list must not disable an existing emoji's hidden guild selector.
        root.fetched.insert(
            format!("{EMOJIS_PREFIX}7"),
            Value::Array(vec![json!({"animated":false}); 50]),
        );
        root.edit_server_emoji(7, 81, "renamed".into(), false, cx);
    });
    cx.run_until_parked();
    root.update(cx, |root, cx| {
        let studio = root
            .emoji_studio
            .as_mut()
            .expect("original available without a CDN request");
        assert_eq!(studio.source.as_ref().unwrap().bytes, original);
        let transform = studio.transform.as_mut().unwrap();
        assert_eq!(transform.width, 512.);
        transform.set_offset(-144., 0.);
        root.schedule_emoji_studio_crop(cx);
        let studio = root.emoji_studio.as_mut().unwrap();
        studio.transform.as_mut().unwrap().set_offset(144., 0.);
        root.schedule_emoji_studio_crop(cx);
        // Finish immediately after moving the image, before either result can arrive.
        root.submit_emoji_studio(cx);
        root.submit_emoji_studio(cx);
        assert!(root.emoji_studio.as_ref().unwrap().finish_after_crop);
        no_studio_writes(&mut queue);
    });
    cx.run_until_parked();
    let (second, body) = next_request(&mut queue, reqwest::Method::POST, "/guilds/7/emojis");
    no_studio_writes(&mut queue);
    assert_eq!(body["name"], "renamed");
    assert_eq!(pixels(&body).get_pixel(10, 64).0, [255, 0, 0, 255]);
    receive(
        &root,
        cx,
        &second,
        json!({"ok":false,"status":429,"body":{}}),
    );
    no_studio_writes(&mut queue);
    finish(cx);
    let (retry, retry_body) = next_request(&mut queue, reqwest::Method::POST, "/guilds/7/emojis");
    assert_eq!(retry_body, body);
    receive(
        &root,
        cx,
        &retry,
        json!({"ok":true,"body":{"id":"82","name":"renamed"}}),
    );
    let (delete, replacement) =
        next_request(&mut queue, reqwest::Method::DELETE, "/guilds/7/emojis/81");
    assert_eq!(replacement["replaced_by"], "82");
    receive(
        &root,
        cx,
        &delete,
        json!({"ok":true,"status":204,"body":null}),
    );
    root.update(cx, |root, cx| {
        assert!(root.emoji_studio.is_none());
        assert!(root.emoji_originals.get(7, 81).is_none());
        root.edit_server_emoji(7, 82, "renamed".into(), false, cx);
    });
    cx.run_until_parked();
    root.update(cx, |root, cx| {
        let studio = root
            .emoji_studio
            .as_mut()
            .expect("new id uses the uncropped upload");
        assert_eq!(studio.source.as_ref().unwrap().bytes, original);
        studio.transform.as_mut().unwrap().set_offset(-144., 0.);
        root.schedule_emoji_studio_crop(cx);
    });
    cx.run_until_parked();
    finish(cx);
    let (_, last) = next_request(&mut queue, reqwest::Method::POST, "/guilds/7/emojis");
    assert_eq!(pixels(&last).get_pixel(115, 64).0, [0, 0, 255, 255]);
    root.update(cx, |root, cx| {
        root.end_account_session(cx);
        assert!(root.emoji_studio.is_none());
        assert!(root.emoji_originals.get(7, 82).is_none());
    });
    app.update(|cx| cx.quit());
    app.run_until_parked();
}
