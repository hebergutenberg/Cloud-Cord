//! PetPet (`src/plugins/petpet/index.ts`, GPL-3.0-or-later):
//! `/petpet` slash command generating an animated headpat GIF and attaching it to the active channel composer.

use super::super::Root;
use super::super::slash::{BOOLEAN, Filled, INTEGER, Opt, STRING, USER, string_value};
use crate::net::Request;
use crate::plugins::petpet::{
    DEFAULT_DELAY_MS, DEFAULT_RESOLUTION, FRAMES, MAX_RESOLUTION, MIN_DELAY_MS, compose_gif,
    frame_url,
};
use base64::Engine as _;
use dc_state::Id;
use gpui::Context;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;

const ID: &str = "PetPet";
const SRC_KEY: &str = "plugin-petpet-src:";
const FRAME_KEY: &str = "plugin-petpet-frame:";

struct PendingPetPet {
    channel: Id,
    delay_ms: u16,
    resolution: u32,
}

#[derive(Default)]
struct PetState {
    next_id: u64,
    pending: HashMap<u64, PendingPetPet>,
    frames: [Option<Vec<u8>>; FRAMES],
    frames_requested: bool,
}

thread_local! {
    static STATE: RefCell<PetState> = RefCell::new(PetState::default());
}

pub(in crate::ui) fn command_options() -> Vec<Opt> {
    vec![
        Opt::new(
            "delay",
            INTEGER,
            "The delay between each frame. Defaults to 20.",
            false,
        ),
        Opt::new(
            "resolution",
            INTEGER,
            "Resolution for the gif. Defaults to 128.",
            false,
        ),
        Opt::new("url", STRING, "URL or local path to image to use", false),
        Opt::new("user", USER, "User whose avatar to use as image", false),
        Opt::new(
            "no-server-pfp",
            BOOLEAN,
            "Use the normal avatar instead of the server specific one",
            false,
        ),
    ]
}

fn frame_cache_dir() -> PathBuf {
    std::env::temp_dir().join("cloudcord-petpet-frames")
}

fn ensure_frames_loaded(root: &Root) {
    let should_fetch = STATE.with(|c| {
        let mut st = c.borrow_mut();
        if st.frames_requested {
            return false;
        }
        st.frames_requested = true;
        let dir = frame_cache_dir();
        let mut missing = false;
        for i in 0..FRAMES {
            let path = dir.join(format!("pet{i}.gif"));
            if let Ok(bytes) = std::fs::read(&path) {
                st.frames[i] = Some(bytes);
            } else {
                missing = true;
            }
        }
        missing
    });
    if should_fetch && !crate::inert::on() {
        for i in 0..FRAMES {
            let cached = STATE.with(|c| c.borrow().frames[i].is_some());
            if !cached {
                let _ = root.requests.send(Request::PluginFetchBytes {
                    key: format!("{FRAME_KEY}{i}"),
                    url: frame_url(i),
                });
            }
        }
    }
}

impl Root {
    pub(in crate::ui) fn petpet_run(
        &mut self,
        filled: &[Filled],
        channel: Id,
        cx: &mut Context<Self>,
    ) {
        if crate::plugins::bypassed() || !crate::plugin_on!("PetPet") {
            return;
        }
        crate::plugins::note(ID);
        ensure_frames_loaded(self);

        let delay_raw = filled
            .iter()
            .find(|f| f.opt.name == "delay")
            .and_then(|f| f.value.as_i64())
            .unwrap_or(i64::from(DEFAULT_DELAY_MS));
        let delay_ms = (delay_raw.clamp(i64::from(MIN_DELAY_MS), 500)) as u16;

        let res_raw = filled
            .iter()
            .find(|f| f.opt.name == "resolution")
            .and_then(|f| f.value.as_i64())
            .unwrap_or(i64::from(DEFAULT_RESOLUTION));
        let resolution = (res_raw.clamp(32, i64::from(MAX_RESOLUTION))) as u32;

        let url_arg = string_value(filled, "url").trim().to_owned();
        let user_arg = string_value(filled, "user").trim().parse::<Id>().ok();
        let no_server_pfp = filled
            .iter()
            .find(|f| f.opt.name == "no-server-pfp")
            .and_then(|f| f.value.as_bool())
            .unwrap_or(false);

        // 1. Explicit URL or local file path.
        if !url_arg.is_empty() {
            let local_path = PathBuf::from(&url_arg);
            if local_path.is_file() {
                match std::fs::read(&local_path) {
                    Ok(bytes) => {
                        self.finish_petpet_gif(channel, delay_ms, resolution, bytes, cx);
                    }
                    Err(e) => {
                        self.clyde_says(channel, &format!("Failed to read file: {e}"), "Clyde")
                    }
                }
                return;
            }
            if url_arg.starts_with("https://") || url_arg.starts_with("http://") {
                self.start_petpet_fetch(channel, delay_ms, resolution, url_arg);
                return;
            }
            self.clyde_says(channel, "Invalid image URL provided.", "Clyde");
            return;
        }

        // 2. If user wasn't chosen and composer currently holds a local image attachment, use it.
        if user_arg.is_none()
            && let Some(idx) = self.pending_files.iter().position(|p| p.kind == "image")
        {
            let path = self.pending_files[idx].path.clone();
            if let Ok(bytes) = std::fs::read(&path) {
                self.pending_files.remove(idx);
                self.on_pending_file_removed(idx);
                self.finish_petpet_gif(channel, delay_ms, resolution, bytes, cx);
                return;
            }
        }

        // 3. Target user avatar (explicit user or current user).
        let target_id = user_arg
            .or_else(|| self.stores.current_user.as_ref().map(|u| u.id))
            .unwrap_or(0);
        let guild_id = if no_server_pfp {
            None
        } else {
            self.guild_of_channel(channel)
        };
        let avatar_url = guild_id
            .and_then(|gid| {
                self.stores
                    .members
                    .get(gid, target_id)
                    .and_then(|m| m.avatar_url(gid))
            })
            .or_else(|| {
                self.stores
                    .users
                    .get(&target_id)
                    .or_else(|| {
                        self.stores
                            .current_user
                            .as_ref()
                            .filter(|me| me.id == target_id)
                    })
                    .map(|u| match &u.avatar {
                        Some(hash) => super::super::cdn::user_avatar(u.id, hash, 512, false),
                        None => format!(
                            "https://cdn.discordapp.com/embed/avatars/{}.png",
                            u.default_avatar_index()
                        ),
                    })
            });

        match avatar_url {
            Some(url) => self.start_petpet_fetch(channel, delay_ms, resolution, url),
            None => self.clyde_says(channel, "No image specified!", "Clyde"),
        }
    }

    fn start_petpet_fetch(&self, channel: Id, delay_ms: u16, resolution: u32, url: String) {
        let req_id = STATE.with(|c| {
            let mut st = c.borrow_mut();
            st.next_id += 1;
            let id = st.next_id;
            st.pending.insert(
                id,
                PendingPetPet {
                    channel,
                    delay_ms,
                    resolution,
                },
            );
            id
        });
        let _ = self.requests.send(Request::PluginFetchBytes {
            key: format!("{SRC_KEY}{req_id}"),
            url,
        });
    }

    pub(in crate::ui) fn petpet_fetched(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(idx_str) = key.strip_prefix(FRAME_KEY)
            && let Ok(i) = idx_str.parse::<usize>()
            && i < FRAMES
        {
            if body["ok"].as_bool() == Some(true)
                && let Some(b64) = body["b64"].as_str()
                && let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64)
            {
                let dir = frame_cache_dir();
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::fs::write(dir.join(format!("pet{i}.gif")), &bytes);
                STATE.with(|c| c.borrow_mut().frames[i] = Some(bytes));
            }
            return true;
        }
        let Some(id_str) = key.strip_prefix(SRC_KEY) else {
            return false;
        };
        let Ok(req_id) = id_str.parse::<u64>() else {
            return true;
        };
        let Some(job) = STATE.with(|c| c.borrow_mut().pending.remove(&req_id)) else {
            return true;
        };
        if body["ok"].as_bool() != Some(true) {
            self.clyde_says(job.channel, "Failed to download source image.", "Clyde");
            cx.notify();
            return true;
        }
        let Some(b64) = body["b64"].as_str() else {
            self.clyde_says(job.channel, "Invalid image data received.", "Clyde");
            cx.notify();
            return true;
        };
        let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64) else {
            self.clyde_says(job.channel, "Invalid base64 image payload.", "Clyde");
            cx.notify();
            return true;
        };
        self.finish_petpet_gif(job.channel, job.delay_ms, job.resolution, bytes, cx);
        true
    }

    fn finish_petpet_gif(
        &mut self,
        channel: Id,
        delay_ms: u16,
        resolution: u32,
        base_bytes: Vec<u8>,
        cx: &mut Context<Self>,
    ) {
        let frames = STATE.with(|c| c.borrow().frames.clone());
        let task = cx.background_executor().spawn(async move {
            let gif = compose_gif(&base_bytes, &frames, delay_ms, resolution)?;
            let dir = std::env::temp_dir().join("cloudcord-petpet");
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let path = dir.join("petpet.gif");
            std::fs::write(&path, &gif).map_err(|e| e.to_string())?;
            Ok::<PathBuf, String>(path)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |root, cx| {
                match result {
                    Ok(path) => {
                        root.attach_files(vec![path], cx);
                        root.show_success_toast(
                            "Created petpet.gif in message attachments.".to_owned(),
                            cx,
                        );
                    }
                    Err(err) => {
                        root.clyde_says(channel, &err, "Clyde");
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
