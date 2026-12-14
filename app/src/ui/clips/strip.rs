//! The timeline strip, cut as soon as the file's index is read: one thumbnail per cell from the keyframe nearest the
//! cell's time, read by offset and decoded alone, so no cell waits for the whole file. A few decoders work in
//! parallel, the cells at the left edge and under the playhead first, then the largest gaps. Cells whose nearest
//! keyframe lies outside their own stretch of time (clips with fewer keyframes than cells) are cut again at their
//! exact time by the player's forward sweep once the file is loaded. Finished strips go to the disk cache.
use super::player::{Command, Feeder, Shared, Thumb, make_thumb};
use super::strip_cache::{self, Cached};
use dc_clips::mp4::VideoIndex;
use dc_clips::preview::Unit;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Decoders cutting thumbnails at once: enough to fill a strip in a few decode times without a CPU spike, and few
/// enough that the decoders' own buffers stay small while the player reads the file.
const MAX_WORKERS: usize = 2;

/// A strip to cut: one thumbnail per time, `height` device pixels tall. `focus_ms` is the playhead.
pub(super) struct Request {
    pub id: u64,
    pub times: Vec<u64>,
    pub height: u32,
    pub focus_ms: u64,
}

pub(super) enum Message {
    Index(Arc<VideoIndex>),
    Request(Request),
    Quit,
}

/// One keyframe to decode and the cells it fills.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Job {
    pub sample: usize,
    pub slots: Vec<usize>,
}

/// What a strip needs: the keyframes to decode, in the order they are wanted, and the cells to cut again at their
/// exact time afterwards.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Plan {
    pub jobs: Vec<Job>,
    pub refine: Vec<(usize, u64)>,
}

/// The order cells are filled in: the left edge, the cell under the playhead, then always the middle of the widest
/// run of cells not yet ordered, so the strip fills evenly.
pub(super) fn priority(count: usize, focus: usize) -> Vec<usize> {
    let mut order = Vec::with_capacity(count);
    if count == 0 {
        return order;
    }
    let mut taken = vec![false; count];
    for slot in [0, focus.min(count - 1)] {
        if !taken[slot] {
            taken[slot] = true;
            order.push(slot);
        }
    }
    while order.len() < count {
        // The widest run of untaken cells; its middle comes next.
        let mut best: Option<(usize, usize)> = None;
        let mut at = 0;
        while at < count {
            if taken[at] {
                at += 1;
                continue;
            }
            let start = at;
            while at < count && !taken[at] {
                at += 1;
            }
            if best.is_none_or(|(_, len)| at - start > len) {
                best = Some((start, at - start));
            }
        }
        let (start, len) = best.expect("an untaken cell is left");
        let slot = start + len / 2;
        taken[slot] = true;
        order.push(slot);
    }
    order
}

/// Plans a strip of `times` over `index`. A cell takes the keyframe nearest its time; when that keyframe lies outside
/// the cell's own stretch of time (half the spacing either side), the cell is cut again at its exact time later.
pub(super) fn plan(index: &VideoIndex, times: &[u64], focus_ms: u64) -> Plan {
    if index.samples.is_empty() || times.is_empty() {
        return Plan {
            jobs: Vec::new(),
            refine: Vec::new(),
        };
    }
    let spacing = if times.len() > 1 {
        (times[times.len() - 1] - times[0]) / (times.len() as u64 - 1)
    } else {
        index.duration_ms
    };
    let focus = times
        .iter()
        .enumerate()
        .min_by_key(|(_, ms)| ms.abs_diff(focus_ms))
        .map_or(0, |(slot, _)| slot);
    let mut jobs: Vec<Job> = Vec::new();
    let mut refine = Vec::new();
    for slot in priority(times.len(), focus) {
        let ms = times[slot];
        let sample = index.nearest_keyframe(ms);
        let exact = index.sample_at(ms);
        if exact != sample && index.samples[sample].start_ms.abs_diff(ms) * 2 > spacing {
            refine.push((slot, ms));
        }
        match jobs.iter_mut().find(|job| job.sample == sample) {
            Some(job) => job.slots.push(slot),
            None => jobs.push(Job {
                sample,
                slots: vec![slot],
            }),
        }
    }
    Plan { jobs, refine }
}

/// Starts the strip thread for `path`. It waits for the index and a request, and cuts again whenever a new request
/// arrives.
pub(super) fn spawn(
    path: PathBuf,
    shared: Arc<Shared>,
    player: Sender<Command>,
) -> Option<Sender<Message>> {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("clip-strip".into())
        .spawn(move || run(&path, &receiver, &shared, &player))
        .ok()?;
    Some(sender)
}

fn run(path: &Path, receiver: &Receiver<Message>, shared: &Shared, player: &Sender<Command>) {
    let cache = strip_cache::folder();
    // The strip stored for this file is read while the player reads the index, so a reopened clip's strip is ready
    // as soon as the editor asks for it.
    let mut stored = cache
        .as_deref()
        .and_then(|folder| Some(strip_cache::load(folder, &strip_cache::key(path)?)));
    let mut index: Option<Arc<VideoIndex>> = None;
    let mut request: Option<Request> = None;
    let mut next: Option<Message> = None;
    loop {
        let message = match next.take() {
            Some(message) => message,
            None => match receiver.recv() {
                Ok(message) => message,
                Err(_) => return,
            },
        };
        match message {
            Message::Quit => return,
            Message::Index(found) => index = Some(found),
            Message::Request(asked) => request = Some(asked),
        }
        // Only the newest request of a burst is cut.
        while let Ok(message) = receiver.try_recv() {
            match message {
                Message::Quit => return,
                Message::Index(found) => index = Some(found),
                Message::Request(asked) => request = Some(asked),
            }
        }
        // A request that comes before the index waits for it.
        let Some(found) = index.clone() else {
            continue;
        };
        let Some(asked) = request.take() else {
            continue;
        };
        next = cut(
            path,
            &found,
            &asked,
            receiver,
            shared,
            player,
            cache.as_deref(),
            stored.take(),
        );
    }
}

/// Cuts one strip, taking what the disk cache holds (`stored`, else read now) first. Returns the message that
/// interrupted it, if one did.
#[allow(clippy::too_many_arguments)]
fn cut(
    path: &Path,
    index: &VideoIndex,
    request: &Request,
    receiver: &Receiver<Message>,
    shared: &Shared,
    player: &Sender<Command>,
    cache: Option<&Path>,
    stored: Option<Vec<Cached>>,
) -> Option<Message> {
    let plan = plan(index, &request.times, request.focus_ms);
    let key = cache.and_then(|_| strip_cache::key(path));
    // Cached thumbnails at this height are final; at another height they stand in until the new ones arrive.
    let mut kept: HashMap<usize, Cached> = HashMap::new();
    let mut jobs: VecDeque<Job> = VecDeque::new();
    {
        let stored = match (stored, cache, key.as_deref()) {
            (Some(stored), _, _) => stored,
            (None, Some(folder), Some(key)) => strip_cache::load(folder, key),
            _ => Vec::new(),
        };
        let cached: HashMap<u32, Cached> = stored
            .into_iter()
            .map(|thumb| (thumb.sample, thumb))
            .collect();
        let mut ready = Vec::new();
        for job in plan.jobs {
            match cached.get(&(job.sample as u32)) {
                Some(thumb) => {
                    for &slot in &job.slots {
                        ready.push(Thumb {
                            slot,
                            request: request.id,
                            width: thumb.width,
                            height: thumb.height,
                            bgra: thumb.bgra.clone(),
                        });
                    }
                    if thumb.height == request.height {
                        kept.insert(job.sample, thumb.clone());
                    } else {
                        jobs.push_back(job);
                    }
                }
                None => jobs.push_back(job),
            }
        }
        if !ready.is_empty() {
            shared.thumbs.lock().unwrap().extend(ready);
            crate::latency::clip_player(crate::latency::ClipStage::FirstThumb);
        }
    }

    let cancel = AtomicBool::new(false);
    let mut interrupted = None;
    let made: Mutex<Vec<Cached>> = Mutex::new(Vec::new());
    if !jobs.is_empty() {
        let workers = std::thread::available_parallelism()
            .map_or(1, |cores| cores.get() / 4)
            .clamp(1, MAX_WORKERS)
            .min(jobs.len());
        let queue = Mutex::new(jobs);
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..workers)
                .map(|_| {
                    scope.spawn(|| {
                        work(
                            path,
                            index,
                            request,
                            &queue,
                            &cancel,
                            shared,
                            cache.is_some().then_some(&made),
                        );
                    })
                })
                .collect();
            // Waits for the workers while watching for a newer request, which stops them after their current
            // picture.
            while !handles.iter().all(|handle| handle.is_finished())
                && !cancel.load(Ordering::Acquire)
            {
                match receiver.recv_timeout(Duration::from_millis(8)) {
                    Ok(message) => {
                        cancel.store(true, Ordering::Release);
                        interrupted = Some(message);
                    }
                    Err(RecvTimeoutError::Disconnected) => {
                        cancel.store(true, Ordering::Release);
                        interrupted = Some(Message::Quit);
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                }
            }
        });
    }
    if interrupted.is_some() {
        return interrupted;
    }
    let made = made.into_inner().unwrap_or_default();
    // A strip read whole from the cache is not written again.
    if let (Some(folder), Some(key), false) = (cache, key.as_deref(), made.is_empty()) {
        let mut thumbs = made;
        thumbs.extend(kept.into_values());
        thumbs.sort_by_key(|thumb| thumb.sample);
        strip_cache::store(folder, key, &thumbs, strip_cache::BUDGET);
    }
    if !plan.refine.is_empty() {
        let _ = player.send(Command::Refine {
            slots: plan.refine,
            height: request.height,
            request: request.id,
        });
    }
    None
}

/// One decoder's share: takes keyframes off the queue until it is empty or the strip is cancelled.
fn work(
    path: &Path,
    index: &VideoIndex,
    request: &Request,
    queue: &Mutex<VecDeque<Job>>,
    cancel: &AtomicBool,
    shared: &Shared,
    made: Option<&Mutex<Vec<Cached>>>,
) {
    let mut file = std::fs::File::open(path).ok();
    let mut feeder: Option<Feeder> = None;
    loop {
        if cancel.load(Ordering::Acquire) {
            return;
        }
        let Some(job) = queue.lock().unwrap().pop_front() else {
            return;
        };
        let picture = file.as_mut().and_then(|file| {
            let data = index.read_unit(file, job.sample).ok()?;
            let feeder = match feeder.as_mut() {
                Some(feeder) => feeder,
                None => feeder.insert(Feeder::new()?),
            };
            let unit = Unit {
                data,
                start_ms: index.samples[job.sample].start_ms,
                sync: true,
            };
            feeder.picture_at(std::slice::from_ref(&unit), 0)
        });
        if let Some(picture) = picture
            && let Some(thumb) = make_thumb(&picture, 0, request.height)
        {
            drop(picture);
            if let Some(made) = made {
                made.lock().unwrap().push(Cached {
                    sample: job.sample as u32,
                    width: thumb.width,
                    height: thumb.height,
                    bgra: thumb.bgra.clone(),
                });
            }
            if !cancel.load(Ordering::Acquire) {
                let (width, height) = (thumb.width, thumb.height);
                let mut bgra = Some(thumb.bgra);
                let mut ready = Vec::with_capacity(job.slots.len());
                for (at, &slot) in job.slots.iter().enumerate() {
                    let pixels = if at + 1 == job.slots.len() {
                        bgra.take().unwrap_or_default()
                    } else {
                        bgra.clone().unwrap_or_default()
                    };
                    ready.push(Thumb {
                        slot,
                        request: request.id,
                        width,
                        height,
                        bgra: pixels,
                    });
                }
                shared.thumbs.lock().unwrap().extend(ready);
                crate::latency::clip_player(crate::latency::ClipStage::FirstThumb);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dc_clips::mp4::{IndexedSample, VideoSample};

    fn index_of(starts_and_sync: &[(u64, bool)], duration_ms: u64) -> VideoIndex {
        VideoIndex {
            sps: Vec::new(),
            pps: Vec::new(),
            width: 1920,
            height: 1080,
            samples: starts_and_sync
                .iter()
                .map(|&(start_ms, sync)| IndexedSample {
                    offset: 0,
                    size: 0,
                    start_ms,
                    sync,
                })
                .collect(),
            duration_ms,
        }
    }

    #[test]
    fn cells_fill_from_the_left_edge_and_the_playhead_then_the_widest_gaps() {
        assert_eq!(priority(0, 0), Vec::<usize>::new());
        assert_eq!(priority(1, 0), vec![0]);
        assert_eq!(priority(8, 0), vec![0, 4, 2, 6, 1, 3, 5, 7]);
        assert_eq!(priority(8, 5), vec![0, 5, 3, 2, 7, 1, 4, 6]);
        // A playhead past the end is the last cell.
        assert_eq!(priority(3, 9), vec![0, 2, 1]);
        let mut all = priority(13, 6);
        all.sort_unstable();
        assert_eq!(all, (0..13).collect::<Vec<_>>());
    }

    #[test]
    fn a_long_clip_takes_one_keyframe_per_cell_and_a_sparse_one_is_cut_again_exactly() {
        // Two minutes, a keyframe every two seconds, a picture every 100 ms.
        let samples: Vec<(u64, bool)> = (0..1200).map(|i| (i * 100, i % 20 == 0)).collect();
        let index = index_of(&samples, 120_000);
        let times: Vec<u64> = (0..8).map(|i| 7_500 + i * 15_000).collect();
        let found = plan(&index, &times, 0);
        assert!(found.refine.is_empty());
        assert_eq!(found.jobs.len(), 8);
        // Every job is a keyframe, the nearest one to its cell, and the left edge comes first.
        assert_eq!(found.jobs[0].slots, vec![0]);
        assert_eq!(found.jobs[0].sample, 80);
        for job in &found.jobs {
            assert!(index.samples[job.sample].sync);
            let ms = times[job.slots[0]];
            assert!(index.samples[job.sample].start_ms.abs_diff(ms) <= 1_000);
        }

        // Ten seconds with one keyframe: every cell but the first is cut again at its own time, and the single
        // keyframe is decoded once for all of them.
        let samples: Vec<(u64, bool)> = (0..100).map(|i| (i * 100, i == 0)).collect();
        let index = index_of(&samples, 10_000);
        let times: Vec<u64> = (0..8).map(|i| 625 + i * 1_250).collect();
        let found = plan(&index, &times, 5_000);
        assert_eq!(found.jobs.len(), 1);
        assert_eq!(found.jobs[0].sample, 0);
        assert_eq!(found.jobs[0].slots.len(), 8);
        let mut refined: Vec<usize> = found.refine.iter().map(|(slot, _)| *slot).collect();
        refined.sort_unstable();
        assert_eq!(refined, (1..8).collect::<Vec<_>>());
        assert!(found.refine.iter().all(|(slot, ms)| *ms == times[*slot]));
    }

    fn write_clip(path: &Path, frames: usize, keyframe_every: usize) {
        let mut generator = dc_media::synthetic::Generator::new(160, 96, 30, 800_000).unwrap();
        let mut samples = Vec::new();
        let mut sps = Vec::new();
        let mut pps = Vec::new();
        for index in 0..frames {
            let frame = generator
                .next(index % keyframe_every == 0)
                .unwrap()
                .expect("synthetic frame");
            if index == 0 {
                sps = dc_media::h264::nals(&frame.data)
                    .find(|nal| nal[0] & 31 == 7)
                    .unwrap()
                    .to_vec();
                pps = dc_media::h264::nals(&frame.data)
                    .find(|nal| nal[0] & 31 == 8)
                    .unwrap()
                    .to_vec();
            }
            samples.push(VideoSample {
                data: dc_clips::mp4::to_length_prefixed(&frame.data),
                duration: 3_000,
                sync: frame.keyframe,
            });
        }
        let info = dc_clips::sps::parse(&sps).unwrap();
        let video = dc_clips::mp4::VideoInput {
            sps,
            pps,
            info,
            samples,
        };
        let mut out = std::fs::File::create(path).unwrap();
        dc_clips::mp4::write(&mut out, &video, &[], b"{}").unwrap();
    }

    #[test]
    fn the_strip_is_cut_from_the_index_alone_and_comes_back_from_the_disk_cache() {
        let folder = std::env::temp_dir().join(format!("gv-strip-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("clip.mp4");
        // Three seconds at 30 fps, a keyframe every 15 pictures.
        write_clip(&path, 90, 15);
        let index = {
            let mut file = std::fs::File::open(&path).unwrap();
            dc_clips::mp4::read_video_index(&mut file).unwrap()
        };
        let cache = folder.join("strips");
        let (player, refine) = std::sync::mpsc::channel();
        let (_sender, receiver) = std::sync::mpsc::channel();
        let shared = Shared::default();
        let times: Vec<u64> = (0..6).map(|i| 250 + i * 500).collect();
        let request = Request {
            id: 3,
            times: times.clone(),
            height: 24,
            focus_ms: 0,
        };
        assert!(
            cut(
                &path,
                &index,
                &request,
                &receiver,
                &shared,
                &player,
                Some(cache.as_path()),
                None
            )
            .is_none()
        );
        let mut thumbs = std::mem::take(&mut *shared.thumbs.lock().unwrap());
        thumbs.sort_by_key(|thumb| thumb.slot);
        assert_eq!(
            thumbs.iter().map(|thumb| thumb.slot).collect::<Vec<_>>(),
            (0..6).collect::<Vec<_>>()
        );
        for thumb in &thumbs {
            assert_eq!(thumb.request, 3);
            assert_eq!(thumb.height, 24);
            assert_eq!(thumb.bgra.len(), (thumb.width * thumb.height * 4) as usize);
        }
        // Keyframes every 500 ms and cells 500 ms apart: no cell needs its exact picture.
        assert!(refine.try_recv().is_err());

        // The second time every cell comes from the cache, before any decoder starts.
        let key = strip_cache::key(&path).unwrap();
        assert_eq!(strip_cache::load(&cache, &key).len(), 6);
        let again = Shared::default();
        let request = Request {
            id: 4,
            times,
            height: 24,
            focus_ms: 0,
        };
        assert!(
            cut(
                &path,
                &index,
                &request,
                &receiver,
                &again,
                &player,
                Some(cache.as_path()),
                None
            )
            .is_none()
        );
        let cached = std::mem::take(&mut *again.thumbs.lock().unwrap());
        assert_eq!(cached.len(), 6);
        for (fresh, from_disk) in thumbs.iter().zip({
            let mut cached = cached;
            cached.sort_by_key(|thumb| thumb.slot);
            cached
        }) {
            assert_eq!(fresh.bgra, from_disk.bgra);
        }

        // A strip read ahead of the request is used as it is: no file, no folder, no decoder.
        let preloaded = Shared::default();
        let request = Request {
            id: 5,
            times: request.times,
            height: 24,
            focus_ms: 0,
        };
        assert!(
            cut(
                &folder.join("missing.mp4"),
                &index,
                &request,
                &receiver,
                &preloaded,
                &player,
                None,
                Some(strip_cache::load(&cache, &key))
            )
            .is_none()
        );
        let mut early = std::mem::take(&mut *preloaded.thumbs.lock().unwrap());
        early.sort_by_key(|thumb| thumb.slot);
        assert_eq!(early.len(), 6);
        for (fresh, early) in thumbs.iter().zip(&early) {
            assert_eq!(early.request, 5);
            assert_eq!(fresh.bgra, early.bgra);
        }
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_request_sent_before_the_index_is_cut_once_the_index_arrives() {
        let folder = std::env::temp_dir().join(format!("gv-strip-order-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("clip.mp4");
        write_clip(&path, 90, 15);
        let index = {
            let mut file = std::fs::File::open(&path).unwrap();
            dc_clips::mp4::read_video_index(&mut file).unwrap()
        };
        let shared = Arc::new(Shared::default());
        let (player, _refine) = std::sync::mpsc::channel();
        let strip = spawn(path, shared.clone(), player).unwrap();
        strip
            .send(Message::Request(Request {
                id: 7,
                times: (0..4).map(|i| 250 + i * 750).collect(),
                height: 24,
                focus_ms: 0,
            }))
            .unwrap();
        strip.send(Message::Index(Arc::new(index))).unwrap();
        let started = std::time::Instant::now();
        while shared.thumbs.lock().unwrap().len() < 4 {
            assert!(started.elapsed().as_secs() < 30, "the strip never came");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let thumbs = std::mem::take(&mut *shared.thumbs.lock().unwrap());
        assert!(thumbs.iter().all(|thumb| thumb.request == 7));
        let _ = strip.send(Message::Quit);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_sparse_clip_asks_the_player_to_cut_cells_again_at_their_time() {
        let folder = std::env::temp_dir().join(format!("gv-strip-sparse-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("clip.mp4");
        write_clip(&path, 60, 1000);
        let index = {
            let mut file = std::fs::File::open(&path).unwrap();
            dc_clips::mp4::read_video_index(&mut file).unwrap()
        };
        let (player, refine) = std::sync::mpsc::channel();
        let (_sender, receiver) = std::sync::mpsc::channel();
        let shared = Shared::default();
        let request = Request {
            id: 1,
            times: vec![250, 750, 1250, 1750],
            height: 16,
            focus_ms: 0,
        };
        assert!(
            cut(
                &path, &index, &request, &receiver, &shared, &player, None, None
            )
            .is_none()
        );
        // The keyframe stands in for every cell at once.
        assert_eq!(shared.thumbs.lock().unwrap().len(), 4);
        match refine.try_recv() {
            Ok(Command::Refine {
                slots,
                height,
                request,
            }) => {
                assert_eq!(height, 16);
                assert_eq!(request, 1);
                let mut slots: Vec<usize> = slots.into_iter().map(|(slot, _)| slot).collect();
                slots.sort_unstable();
                // The first cell is within half a cell of the keyframe.
                assert_eq!(slots, vec![1, 2, 3]);
            }
            _ => panic!("expected a refine request"),
        }
        let _ = std::fs::remove_dir_all(&folder);
    }
}
