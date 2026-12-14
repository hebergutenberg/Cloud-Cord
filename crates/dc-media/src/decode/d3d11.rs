//! Shared, reference-counted D3D11 video device, `IMFDXGIDeviceManager`, and zero-copy NV12 sharing pool for Media
//! Foundation decoders.
//!
//! Instead of spinning up a fresh `ID3D11Device` per player/stream/thumbnail (~10-25 MiB commit spike each),
//! concurrent Windows decoders targeting the same DXGI adapter share one multithread-protected hardware device.
//! [`D3d11Core`] holds only pure D3D11/DXGI state (device, immediate context, optional shared `ID3D11Fence` pair),
//! separate from [`SharedDevice`] which owns `IMFDXGIDeviceManager`. That split guarantees `IMFDXGIDeviceManager`
//! always drops on a decoder thread before `MFShutdown`, even when UI-held [`SharedNv12Handle`] frames outlive the
//! decoder. When the last [`D3d11Core`] reference drops, the immediate context is cleared/flushed and
//! `IDXGIDevice3::Trim()` releases internal driver pools so zero GPU memory stays pinned while idle.
#![allow(unsafe_code)]

use crate::picture::pack_plane;
use crate::{Error, Layout, Picture, Result};
use std::ffi::c_void;
use std::fmt;
use std::sync::{
    Arc, Mutex, MutexGuard, OnceLock, Weak,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, GENERIC_ALL, HANDLE, HMODULE, LUID},
        Graphics::{
            Direct3D::{
                D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0,
                D3D_FEATURE_LEVEL_11_1,
            },
            Direct3D11::*,
            Dxgi::{
                Common::{DXGI_FORMAT, DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC},
                CreateDXGIFactory1, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
                IDXGIDevice, IDXGIDevice3, IDXGIFactory1, IDXGIResource1,
            },
        },
        Media::MediaFoundation::{
            IMFDXGIBuffer, IMFDXGIDeviceManager, IMFSample, MFCreateDXGIDeviceManager,
        },
    },
    core::{HRESULT, Interface, PCWSTR},
};

/// Upper bound on one decoded output frame buffer (fits 8K 4:2:0 NV12 with stride alignment).
pub(super) const MAX_OUTPUT_BYTES: usize = 64 * 1024 * 1024;
/// Maximum number of lazily allocated shared NV12 textures per active `(crop_w, crop_h)` pool.
pub(crate) const MAX_SHARED_NV12_SLOTS: usize = 8;

static NEXT_DEVICE_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_POOL_ID: AtomicU64 = AtomicU64::new(1);
static SHARED_POOL: OnceLock<Arc<DevicePool>> = OnceLock::new();

fn shared_pool() -> &'static Arc<DevicePool> {
    SHARED_POOL.get_or_init(|| Arc::new(DevicePool::new()))
}

/// Normalizes `target_luid` so `None` (default adapter) and `Some(default_luid)` map to the same slot-table bucket.
pub(super) fn resolve_adapter_luid(target_luid: Option<u64>) -> u64 {
    if let Some(luid) = target_luid {
        return luid;
    }
    if let Some(live) = shared_pool().live_default_luid() {
        return live;
    }
    static DEFAULT_LUID: OnceLock<u64> = OnceLock::new();
    *DEFAULT_LUID.get_or_init(|| {
        // SAFETY: DXGI factory and adapter 0 descriptor query with stack-local out-pointers only.
        unsafe {
            CreateDXGIFactory1::<IDXGIFactory1>()
                .ok()
                .and_then(|factory| factory.EnumAdapters1(0).ok())
                .and_then(|adapter| adapter.GetDesc1().ok())
                .map(|desc| pack_luid(desc.AdapterLuid))
                .unwrap_or(0)
        }
    })
}

#[inline]
fn pack_luid(luid: LUID) -> u64 {
    ((luid.HighPart as u32 as u64) << 32) | (luid.LowPart as u64)
}

/// RAII owner of a Win32 NT kernel handle exported by `CreateSharedHandle`.
struct OwnedNtHandle(HANDLE);

// SAFETY: Win32 NT kernel handles are process-global identifiers valid on any thread until closed once.
unsafe impl Send for OwnedNtHandle {}
unsafe impl Sync for OwnedNtHandle {}

impl OwnedNtHandle {
    fn new(handle: HANDLE) -> Result<Self> {
        if handle.is_invalid() || handle.0.is_null() {
            return Err(Error::unavailable(
                "DXGI/D3D11 shared NT handle was invalid",
            ));
        }
        Ok(Self(handle))
    }

    #[inline]
    fn as_raw_usize(&self) -> usize {
        self.0.0 as usize
    }
}

impl Drop for OwnedNtHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0.0.is_null() {
            // SAFETY: sole owner of this Win32 NT handle created via `CreateSharedHandle`.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

struct PoolEntry {
    id: u64,
    adapter_luid: u64,
    is_default: bool,
    weak: Weak<SharedDevice>,
}

struct DevicePool {
    slots: Mutex<Vec<PoolEntry>>,
    #[cfg(test)]
    trims: AtomicU64,
    #[cfg(test)]
    manager_drops: AtomicU64,
}

impl DevicePool {
    fn new() -> Self {
        Self {
            slots: Mutex::new(Vec::new()),
            #[cfg(test)]
            trims: AtomicU64::new(0),
            #[cfg(test)]
            manager_drops: AtomicU64::new(0),
        }
    }

    fn lock_slots(&self) -> MutexGuard<'_, Vec<PoolEntry>> {
        self.slots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn live_default_luid(&self) -> Option<u64> {
        let slots = self.lock_slots();
        slots
            .iter()
            .find(|entry| entry.is_default && entry.weak.strong_count() > 0)
            .map(|entry| entry.adapter_luid)
    }

    fn acquire(self: &Arc<Self>, target_luid: Option<u64>) -> Result<Arc<SharedDevice>> {
        // Declared outside the mutex guard so dropping any stale last reference never re-enters `clear_if_id` while
        // `self.slots` is still locked.
        let mut stale: Vec<Arc<SharedDevice>> = Vec::new();
        let mut slots = self.lock_slots();
        let mut found: Option<Arc<SharedDevice>> = None;
        slots.retain(|entry| {
            let Some(existing) = entry.weak.upgrade() else {
                return false;
            };
            let matches = match target_luid {
                Some(wanted) => entry.adapter_luid == wanted,
                None => entry.is_default,
            };
            if !matches {
                return true;
            }
            // SAFETY: querying device removal status on a live free-threaded `ID3D11Device`.
            let healthy = !existing.core.is_lost()
                && unsafe { existing.core.device.GetDeviceRemovedReason() }.is_ok();
            if healthy {
                found = Some(existing);
                true
            } else {
                tracing::debug!(
                    device_id = existing.core.id,
                    adapter_luid = existing.core.adapter_luid,
                    "discarding removed shared D3D11 video device"
                );
                existing.core.lost.store(true, Ordering::Release);
                stale.push(existing);
                false
            }
        });
        if let Some(existing) = found {
            drop(slots);
            drop(stale);
            return Ok(existing);
        }

        let (created, is_default) = SharedDevice::create(Arc::clone(self), target_luid)?;
        let created = Arc::new(created);
        slots.push(PoolEntry {
            id: created.core.id,
            adapter_luid: created.core.adapter_luid,
            is_default,
            weak: Arc::downgrade(&created),
        });
        drop(slots);
        drop(stale);
        Ok(created)
    }

    fn clear_if_id(&self, id: u64) {
        let mut slots = self.lock_slots();
        slots.retain(|entry| entry.id != id && entry.weak.strong_count() > 0);
    }

    #[cfg(test)]
    fn active_count(&self) -> usize {
        self.lock_slots()
            .iter()
            .map(|entry| entry.weak.strong_count())
            .sum()
    }

    #[cfg(test)]
    fn has_cached_slot(&self) -> bool {
        !self.lock_slots().is_empty()
    }

    #[cfg(test)]
    fn trim_count(&self) -> u64 {
        self.trims.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    fn manager_drop_count(&self) -> u64 {
        self.manager_drops.load(Ordering::Relaxed)
    }
}

/// Shared `ID3D11Fence` pair (`ready` producer->consumer, `release` consumer->producer) for one [`D3d11Core`].
struct SharedFences {
    context4: ID3D11DeviceContext4,
    ready: ID3D11Fence,
    ready_handle: OwnedNtHandle,
    release: ID3D11Fence,
    release_handle: OwnedNtHandle,
    next_ready: AtomicU64,
    next_release: AtomicU64,
}

impl SharedFences {
    fn try_create(device: &ID3D11Device, context: &ID3D11DeviceContext) -> Option<Self> {
        let device5 = match device.cast::<ID3D11Device5>() {
            Ok(d) => d,
            Err(err) => {
                tracing::debug!(
                    "ID3D11Device5 unavailable; falling back to staging readback: {err}"
                );
                return None;
            }
        };
        let context4 = match context.cast::<ID3D11DeviceContext4>() {
            Ok(c) => c,
            Err(err) => {
                tracing::debug!(
                    "ID3D11DeviceContext4 unavailable; falling back to staging readback: {err}"
                );
                return None;
            }
        };
        // SAFETY: `device5` is a live multithread-protected D3D11 device; exported NT handles are immediately wrapped
        // in RAII `OwnedNtHandle` values so no handle leaks on partial failure.
        unsafe {
            let mut ready: Option<ID3D11Fence> = None;
            if let Err(err) = device5.CreateFence(0, D3D11_FENCE_FLAG_SHARED, &mut ready) {
                tracing::debug!(
                    "D3D11 shared ready fence unavailable; falling back to staging readback: {err}"
                );
                return None;
            }
            let ready = ready?;
            let ready_raw = match ready.CreateSharedHandle(None, GENERIC_ALL.0, PCWSTR::null()) {
                Ok(handle) => handle,
                Err(err) => {
                    tracing::debug!(
                        "D3D11 ready fence CreateSharedHandle failed; falling back to staging readback: {err}"
                    );
                    return None;
                }
            };
            let ready_handle = OwnedNtHandle::new(ready_raw).ok()?;

            let mut release: Option<ID3D11Fence> = None;
            if let Err(err) = device5.CreateFence(0, D3D11_FENCE_FLAG_SHARED, &mut release) {
                tracing::debug!(
                    "D3D11 shared release fence unavailable; falling back to staging readback: {err}"
                );
                return None;
            }
            let release = release?;
            let release_raw = match release.CreateSharedHandle(None, GENERIC_ALL.0, PCWSTR::null())
            {
                Ok(handle) => handle,
                Err(err) => {
                    tracing::debug!(
                        "D3D11 release fence CreateSharedHandle failed; falling back to staging readback: {err}"
                    );
                    return None;
                }
            };
            let release_handle = OwnedNtHandle::new(release_raw).ok()?;

            Some(Self {
                context4,
                ready,
                ready_handle,
                release,
                release_handle,
                next_ready: AtomicU64::new(0),
                next_release: AtomicU64::new(0),
            })
        }
    }
}

/// Pure D3D11/DXGI core shared between decoder instances and UI-held [`SharedNv12Handle`] frames.
///
/// Holds **no** Media Foundation COM objects, so dropping the last reference on the UI thread after `MFShutdown` is
/// always safe. Field order ensures fences and exported NT handles drop before `context` and `device`.
struct D3d11Core {
    id: u64,
    adapter_luid: u64,
    fences: Option<SharedFences>,
    context: ID3D11DeviceContext,
    device: ID3D11Device,
    context_lock: Mutex<()>,
    lost: AtomicBool,
    pool: Arc<DevicePool>,
}

// SAFETY: `ID3D11Device`, `ID3D11DeviceContext`, `ID3D11DeviceContext4`, and `ID3D11Fence` are free-threaded objects
// created with `ID3D11Multithread::SetMultithreadProtected(true)` and immediate-context work is serialized by
// `context_lock`. D3D11/DXGI objects do not depend on COM apartments or Media Foundation runtime lifetime.
unsafe impl Send for D3d11Core {}
unsafe impl Sync for D3d11Core {}

impl D3d11Core {
    fn lock_context(&self) -> MutexGuard<'_, ()> {
        self.context_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[inline]
    fn is_lost(&self) -> bool {
        self.lost.load(Ordering::Acquire)
    }

    fn check_device_removed(&self, code: HRESULT) -> bool {
        // SAFETY: querying device removal status on a live free-threaded `ID3D11Device`.
        let removed =
            is_device_removed(code) || unsafe { self.device.GetDeviceRemovedReason() }.is_err();
        if removed {
            self.lost.store(true, Ordering::Release);
            self.pool.clear_if_id(self.id);
        }
        removed
    }

    fn read_nv12_packed(
        &self,
        texture: &ID3D11Texture2D,
        width: u32,
        height: u32,
    ) -> Option<Arc<[u8]>> {
        if self.is_lost() {
            return None;
        }
        let packed_len = Layout::Nv12.len(width, height)?;
        if packed_len > MAX_OUTPUT_BYTES {
            return None;
        }
        let staging_desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        // SAFETY: `texture` belongs to `self.device`; a transient staging texture avoids retaining GPU/CPU memory
        // once the on-demand readback finishes; immediate-context access is serialized by `context_lock`, and `Map`
        // is always balanced by `Unmap`.
        unsafe {
            let mut staging = None;
            if let Err(err) = self
                .device
                .CreateTexture2D(&staging_desc, None, Some(&mut staging))
            {
                self.check_device_removed(err.code());
                return None;
            }
            let staging = staging?;
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            {
                let _ctx_guard = self.lock_context();
                self.context
                    .CopySubresourceRegion(&staging, 0, 0, 0, 0, texture, 0, None);
                if let Err(err) =
                    self.context
                        .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                {
                    self.check_device_removed(err.code());
                    return None;
                }
            }
            struct UnmapGuard<'a> {
                core: &'a D3d11Core,
                tex: &'a ID3D11Texture2D,
            }
            impl Drop for UnmapGuard<'_> {
                fn drop(&mut self) {
                    let _ctx_guard = self.core.lock_context();
                    // SAFETY: balances `Map` above on the same staging texture.
                    unsafe {
                        self.core.context.Unmap(self.tex, 0);
                    }
                }
            }
            let _unmap = UnmapGuard {
                core: self,
                tex: &staging,
            };
            if mapped.pData.is_null() {
                return None;
            }
            let stride = mapped.RowPitch as usize;
            let (w, h) = (width as usize, height as usize);
            let luma_len = stride.checked_mul(h)?;
            let chroma_rows = h.div_ceil(2);
            let total_bytes = stride.checked_mul(h.checked_add(chroma_rows)?)?;
            if total_bytes > MAX_OUTPUT_BYTES {
                return None;
            }
            let bytes = std::slice::from_raw_parts(mapped.pData.cast::<u8>(), total_bytes);
            let (luma, chroma) = bytes.split_at(luma_len);
            let mut out = Vec::with_capacity(packed_len);
            pack_plane(&mut out, luma, stride, w, h)?;
            pack_plane(&mut out, chroma, stride, w.div_ceil(2) * 2, chroma_rows)?;
            (out.len() == packed_len).then(|| Arc::from(out))
        }
    }
}

impl Drop for D3d11Core {
    fn drop(&mut self) {
        self.pool.clear_if_id(self.id);
        // SAFETY: last `Arc<D3d11Core>` is dropping; `ClearState`, `Flush`, and `IDXGIDevice3::Trim` are pure
        // D3D11/DXGI calls with no Media Foundation dependency.
        unsafe {
            if !self.is_lost() && self.device.GetDeviceRemovedReason().is_ok() {
                let _ctx_guard = self.lock_context();
                self.context.ClearState();
                self.context.Flush();
                if let Ok(dxgi) = self.device.cast::<IDXGIDevice3>() {
                    dxgi.Trim();
                    #[cfg(test)]
                    self.pool.trims.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }
}

// Field order: `manager` releases its reference to `core.device` while the decoder thread's Media Foundation
// `Runtime` is still alive; `core` may outlive `SharedDevice` (and `MFShutdown`) via UI-held `SharedNv12Handle`s.
struct SharedDevice {
    manager: IMFDXGIDeviceManager,
    core: Arc<D3d11Core>,
}

// SAFETY: every decoder thread enters the COM MTA via `mfrt::Runtime::open()`; `IMFDXGIDeviceManager` is thread-safe
// by Media Foundation contract and is dropped before `MFShutdown`; `D3d11Core` is `Send + Sync`.
unsafe impl Send for SharedDevice {}
unsafe impl Sync for SharedDevice {}

impl SharedDevice {
    fn create(pool: Arc<DevicePool>, target_luid: Option<u64>) -> Result<(Self, bool)> {
        let levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
        let flags = D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT;
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        let (adapter_luid, is_default) = match target_luid {
            Some(wanted) => {
                // SAFETY: DXGI factory enumeration and `D3D11CreateDevice` with stack-local out-pointers.
                unsafe {
                    let factory = CreateDXGIFactory1::<IDXGIFactory1>()
                        .map_err(|e| Error::unavailable(format!("DXGI factory: {e}")))?;
                    let mut chosen = None;
                    for index in 0u32.. {
                        let Ok(adapter) = factory.EnumAdapters1(index) else {
                            break;
                        };
                        if let Ok(desc) = adapter.GetDesc1()
                            && pack_luid(desc.AdapterLuid) == wanted
                        {
                            chosen = Some((adapter, index == 0));
                            break;
                        }
                    }
                    let (adapter, is_default) = chosen.ok_or_else(|| {
                        Error::unavailable(format!(
                            "D3D11 video adapter LUID {wanted:#018x} not found"
                        ))
                    })?;
                    D3D11CreateDevice(
                        &adapter,
                        D3D_DRIVER_TYPE_UNKNOWN,
                        HMODULE::default(),
                        flags,
                        Some(&levels),
                        D3D11_SDK_VERSION,
                        Some(&mut device),
                        None,
                        Some(&mut context),
                    )
                    .map_err(|e| Error::unavailable(format!("D3D11 video device: {e}")))?;
                    (wanted, is_default)
                }
            }
            None => {
                // SAFETY: out-pointers point to stack locals; flags request a hardware video-capable D3D11 device.
                unsafe {
                    D3D11CreateDevice(
                        None,
                        D3D_DRIVER_TYPE_HARDWARE,
                        HMODULE::default(),
                        flags,
                        Some(&levels),
                        D3D11_SDK_VERSION,
                        Some(&mut device),
                        None,
                        Some(&mut context),
                    )
                    .map_err(|e| Error::unavailable(format!("D3D11 video device: {e}")))?;
                }
                let dev_ref = device
                    .as_ref()
                    .ok_or_else(|| Error::unavailable("D3D11 device was null"))?;
                // SAFETY: querying the DXGI adapter descriptor of the freshly created device.
                let luid = unsafe {
                    dev_ref
                        .cast::<IDXGIDevice>()
                        .and_then(|dxgi| dxgi.GetAdapter())
                        .and_then(|adapter| adapter.GetDesc())
                        .map(|desc| pack_luid(desc.AdapterLuid))
                        .unwrap_or(0)
                };
                (luid, true)
            }
        };
        let device = device.ok_or_else(|| Error::unavailable("D3D11 device was null"))?;
        let context = context.ok_or_else(|| Error::unavailable("D3D11 context was null"))?;
        // SAFETY: `ID3D11Multithread` enables the runtime critical section shared across D3D11 video threads and our
        // immediate-context operations; `MFCreateDXGIDeviceManager` binds the device on this MF runtime thread.
        unsafe {
            let mt = context
                .cast::<ID3D11Multithread>()
                .or_else(|_| device.cast::<ID3D11Multithread>())
                .map_err(|e| Error::unavailable(format!("D3D11 multithread protection: {e}")))?;
            let _ = mt.SetMultithreadProtected(true);
            let mut reset_token = 0u32;
            let mut manager: Option<IMFDXGIDeviceManager> = None;
            MFCreateDXGIDeviceManager(&mut reset_token, &mut manager)
                .map_err(|e| Error::unavailable(format!("DXGI device manager: {e}")))?;
            let manager =
                manager.ok_or_else(|| Error::unavailable("DXGI device manager was null"))?;
            manager
                .ResetDevice(&device, reset_token)
                .map_err(|e| Error::unavailable(format!("DXGI ResetDevice: {e}")))?;
            let fences = SharedFences::try_create(&device, &context);
            let core = Arc::new(D3d11Core {
                id: NEXT_DEVICE_ID.fetch_add(1, Ordering::Relaxed),
                adapter_luid,
                fences,
                context,
                device,
                context_lock: Mutex::new(()),
                lost: AtomicBool::new(false),
                pool,
            });
            Ok((Self { manager, core }, is_default))
        }
    }
}

impl Drop for SharedDevice {
    fn drop(&mut self) {
        self.core.pool.clear_if_id(self.core.id);
        #[cfg(test)]
        self.core.pool.manager_drops.fetch_add(1, Ordering::Relaxed);
    }
}

/// One shared `DXGI_FORMAT_NV12` texture slot inside a [`SharedNv12Pool`].
struct SharedSlot {
    texture: ID3D11Texture2D,
    nt_handle: OwnedNtHandle,
    /// `true` while a [`SharedNv12Handle`] lease owns this slot.
    in_use: AtomicBool,
    /// Highest consumer `release_fence` value that must complete before overwriting this slot (`0` if never drawn).
    release_value: AtomicU64,
}

// SAFETY: `ID3D11Texture2D` is free-threaded on a multithread-protected device; `OwnedNtHandle` and atomics are
// thread-safe.
unsafe impl Send for SharedSlot {}
unsafe impl Sync for SharedSlot {}

/// Lazily allocated `1..=8`-slot ring of shared `DXGI_FORMAT_NV12` textures for one exact even `(width, height)`.
///
/// Field order: `slots` drop their `ID3D11Texture2D` and NT handles before `core` drops and calls `Trim()`.
struct SharedNv12Pool {
    id: u64,
    width: u32,
    height: u32,
    slots: [OnceLock<SharedSlot>; MAX_SHARED_NV12_SLOTS],
    core: Arc<D3d11Core>,
}

impl SharedNv12Pool {
    fn new(core: Arc<D3d11Core>, width: u32, height: u32) -> Self {
        Self {
            id: NEXT_POOL_ID.fetch_add(1, Ordering::Relaxed),
            width,
            height,
            slots: std::array::from_fn(|_| OnceLock::new()),
            core,
        }
    }

    fn create_slot(&self) -> Result<SharedSlot> {
        let misc = (D3D11_RESOURCE_MISC_SHARED.0 | D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0) as u32;
        let bind_primary = (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32;
        let bind_fallback = D3D11_BIND_SHADER_RESOURCE.0 as u32;
        let make_desc = |bind_flags| D3D11_TEXTURE2D_DESC {
            Width: self.width,
            Height: self.height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: bind_flags,
            CPUAccessFlags: 0,
            MiscFlags: misc,
        };
        // SAFETY: creates a fence-synced (non-keyed-mutex, non-decoder) shared NV12 texture on `self.core.device`
        // and immediately wraps its exported NT handle in `OwnedNtHandle`.
        unsafe {
            let mut texture = None;
            let primary_desc = make_desc(bind_primary);
            if let Err(primary_err) =
                self.core
                    .device
                    .CreateTexture2D(&primary_desc, None, Some(&mut texture))
            {
                if self.core.check_device_removed(primary_err.code()) {
                    return Err(Error::failed(format!(
                        "D3D11 shared NV12 texture (device removed): {primary_err}"
                    )));
                }
                let fallback_desc = make_desc(bind_fallback);
                if let Err(fallback_err) =
                    self.core
                        .device
                        .CreateTexture2D(&fallback_desc, None, Some(&mut texture))
                {
                    self.core.check_device_removed(fallback_err.code());
                    return Err(Error::unavailable(format!(
                        "D3D11 shared NV12 texture: {fallback_err}"
                    )));
                }
            }
            let texture =
                texture.ok_or_else(|| Error::unavailable("D3D11 shared NV12 texture was null"))?;
            let mut actual = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut actual);
            if (actual.MiscFlags & D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX.0 as u32) != 0
                || (actual.BindFlags & D3D11_BIND_DECODER.0 as u32) != 0
            {
                return Err(Error::unavailable(
                    "D3D11 shared NV12 texture has unsupported keyed-mutex or decoder flags",
                ));
            }
            let resource: IDXGIResource1 = texture
                .cast()
                .map_err(|e| Error::unavailable(format!("IDXGIResource1 cast: {e}")))?;
            let raw_handle = resource
                .CreateSharedHandle(None, GENERIC_ALL.0, PCWSTR::null())
                .map_err(|e| {
                    self.core.check_device_removed(e.code());
                    Error::unavailable(format!("IDXGIResource1::CreateSharedHandle: {e}"))
                })?;
            let nt_handle = OwnedNtHandle::new(raw_handle)?;
            Ok(SharedSlot {
                texture,
                nt_handle,
                in_use: AtomicBool::new(true),
                release_value: AtomicU64::new(0),
            })
        }
    }

    /// Acquires a completed or newly allocated slot (non-blocking), copies `src[subresource]` (optionally cropped by
    /// an even `src_box`), signals `ready_fence`, and flushes the immediate context.
    ///
    /// Returns `Ok(None)` when shared fences are unavailable or all [`MAX_SHARED_NV12_SLOTS`] slots are busy so the
    /// caller can fall back to per-frame staging readback.
    fn acquire_and_copy(
        self: &Arc<Self>,
        src: &ID3D11Texture2D,
        subresource: u32,
        src_box: Option<D3D11_BOX>,
    ) -> Result<Option<SharedNv12Handle>> {
        let Some(fences) = self.core.fences.as_ref() else {
            return Ok(None);
        };
        if self.core.is_lost() {
            return Err(Error::failed("D3D11 video device lost"));
        }
        // SAFETY: querying `GetCompletedValue` on a live shared `ID3D11Fence` is non-blocking and thread-safe.
        let completed = unsafe { fences.release.GetCompletedValue() };
        if completed == u64::MAX && self.core.check_device_removed(HRESULT(0)) {
            return Err(Error::failed("D3D11 video device removed"));
        }

        let mut picked: Option<usize> = None;
        for (idx, cell) in self.slots.iter().enumerate() {
            let Some(slot) = cell.get() else {
                continue;
            };
            if slot.in_use.load(Ordering::Acquire) {
                continue;
            }
            let rv = slot.release_value.load(Ordering::Acquire);
            if rv != 0 && completed < rv {
                continue;
            }
            if slot
                .in_use
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                let rv_after = slot.release_value.load(Ordering::Acquire);
                if rv_after != 0 && completed < rv_after {
                    slot.in_use.store(false, Ordering::Release);
                    continue;
                }
                slot.release_value.store(0, Ordering::Release);
                picked = Some(idx);
                break;
            }
        }

        if picked.is_none() {
            for (idx, cell) in self.slots.iter().enumerate() {
                if cell.get().is_some() {
                    continue;
                }
                let created = self.create_slot()?;
                if cell.set(created).is_ok() {
                    picked = Some(idx);
                    break;
                }
            }
        }

        let Some(slot_index) = picked else {
            return Ok(None);
        };

        struct SlotRollback<'a> {
            pool: &'a SharedNv12Pool,
            index: usize,
            armed: bool,
        }
        impl Drop for SlotRollback<'_> {
            fn drop(&mut self) {
                if self.armed {
                    self.pool.release_slot(self.index as u32);
                }
            }
        }
        let mut rollback = SlotRollback {
            pool: self,
            index: slot_index,
            armed: true,
        };
        let slot = self.slots[slot_index]
            .get()
            .ok_or_else(|| Error::failed("missing shared NV12 slot"))?;

        let ready_value = {
            let _ctx_guard = self.core.lock_context();
            let box_ptr = src_box.as_ref().map(|b| b as *const D3D11_BOX);
            // SAFETY: `src` and `slot.texture` belong to `self.core.device`; immediate-context access is serialized
            // by `context_lock`, so `ready_value` is allocated and signaled in strictly ascending order.
            unsafe {
                self.core.context.CopySubresourceRegion(
                    &slot.texture,
                    0,
                    0,
                    0,
                    0,
                    src,
                    subresource,
                    box_ptr,
                );
                let val = fences.next_ready.fetch_add(1, Ordering::Relaxed) + 1;
                if let Err(err) = fences.context4.Signal(&fences.ready, val) {
                    self.core.check_device_removed(err.code());
                    return Err(Error::failed(format!("D3D11 ready fence signal: {err}")));
                }
                self.core.context.Flush();
                val
            }
        };

        rollback.armed = false;
        Ok(Some(SharedNv12Handle {
            inner: Arc::new(SharedNv12Lease {
                pool: Arc::clone(self),
                slot_index: slot_index as u32,
                ready_value,
                cpu_cache: OnceLock::new(),
            }),
        }))
    }

    #[inline]
    fn release_slot(&self, slot_index: u32) {
        if let Some(slot) = self.slots.get(slot_index as usize).and_then(OnceLock::get) {
            slot.in_use.store(false, Ordering::Release);
        }
    }
}

struct SharedNv12Lease {
    pool: Arc<SharedNv12Pool>,
    slot_index: u32,
    ready_value: u64,
    cpu_cache: OnceLock<Option<Arc<[u8]>>>,
}

impl Drop for SharedNv12Lease {
    fn drop(&mut self) {
        // Non-blocking release: if the consumer never drew this frame, `release_value` stays `0` and the slot can be
        // reused immediately without waiting on an unsignaled fence.
        self.pool.release_slot(self.slot_index);
    }
}

/// Safe, reference-counted lease on one zero-copy shared D3D11 `DXGI_FORMAT_NV12` texture slot.
///
/// Cloning is an `Arc` bump sharing the same slot lease and lazy CPU readback cache. Dropping the last clone is
/// strictly non-blocking and releases only pure D3D11/DXGI objects (never `IMFDXGIDeviceManager`).
#[derive(Clone)]
pub struct SharedNv12Handle {
    inner: Arc<SharedNv12Lease>,
}

impl SharedNv12Handle {
    /// Width of the exact cropped NV12 surface in pixels (always even and nonzero).
    #[inline]
    pub fn width(&self) -> u32 {
        self.inner.pool.width
    }

    /// Height of the exact cropped NV12 surface in pixels (always even and nonzero).
    #[inline]
    pub fn height(&self) -> u32 {
        self.inner.pool.height
    }

    /// Strictly monotonic identifier of the producer D3D11 device (fence cache key).
    #[inline]
    pub fn device_id(&self) -> u64 {
        self.inner.pool.core.id
    }

    /// Packed DXGI adapter LUID `((high as u32 as u64) << 32) | (low as u64)`.
    #[inline]
    pub fn adapter_luid(&self) -> u64 {
        self.inner.pool.core.adapter_luid
    }

    /// Strictly monotonic identifier of the owning shared NV12 slot pool.
    #[inline]
    pub fn pool_id(&self) -> u64 {
        self.inner.pool.id
    }

    /// Zero-based slot index within the pool (`0..MAX_SHARED_NV12_SLOTS`).
    #[inline]
    pub fn slot_index(&self) -> u32 {
        self.inner.slot_index
    }

    /// Raw Win32 NT `HANDLE` of this slot's shared NV12 texture, kept alive while `self` is alive.
    #[inline]
    pub fn texture_nt_handle(&self) -> usize {
        self.inner
            .pool
            .slots
            .get(self.inner.slot_index as usize)
            .and_then(OnceLock::get)
            .map_or(0, |slot| slot.nt_handle.as_raw_usize())
    }

    /// Raw Win32 NT `HANDLE` of the producer-ready `ID3D11Fence`, kept alive while `self` is alive.
    #[inline]
    pub fn ready_fence_nt_handle(&self) -> usize {
        self.inner
            .pool
            .core
            .fences
            .as_ref()
            .map_or(0, |f| f.ready_handle.as_raw_usize())
    }

    /// Raw Win32 NT `HANDLE` of the consumer-release `ID3D11Fence`, kept alive while `self` is alive.
    #[inline]
    pub fn release_fence_nt_handle(&self) -> usize {
        self.inner
            .pool
            .core
            .fences
            .as_ref()
            .map_or(0, |f| f.release_handle.as_raw_usize())
    }

    /// Fence value on `ready_fence` that the consumer must wait on before reading this slot.
    #[inline]
    pub fn ready_value(&self) -> u64 {
        self.inner.ready_value
    }

    /// Allocates the next strictly monotonic value for signaling `release_fence`.
    #[inline]
    pub fn next_release_value(&self) -> u64 {
        self.inner
            .pool
            .core
            .fences
            .as_ref()
            .map_or(0, |f| f.next_release.fetch_add(1, Ordering::Relaxed) + 1)
    }

    /// Records that the consumer successfully called `ID3D11DeviceContext4::Signal(release_fence, release_value)`.
    ///
    /// Callers must invoke this **only** when `Signal` returns `Ok(())`; skipping it on error prevents stalling the
    /// slot on an unsignaled fence value.
    #[inline]
    pub fn mark_released(&self, release_value: u64) {
        if release_value == 0 {
            return;
        }
        if let Some(slot) = self
            .inner
            .pool
            .slots
            .get(self.inner.slot_index as usize)
            .and_then(OnceLock::get)
        {
            slot.release_value
                .fetch_max(release_value, Ordering::AcqRel);
        }
    }

    /// Checks whether the producer D3D11 device was removed and evicts it from the shared pool if so.
    pub fn report_device_error(&self) {
        let _ = self.inner.pool.core.check_device_removed(HRESULT(0));
    }

    /// Lazily reads back and caches tightly packed CPU NV12 bytes for CPU-only consumers (overlay, zoom minimap,
    /// debug preview, clip thumbnails, screenshots).
    pub fn to_cpu_nv12(&self) -> Option<Arc<[u8]>> {
        self.inner
            .cpu_cache
            .get_or_init(|| {
                let slot = self
                    .inner
                    .pool
                    .slots
                    .get(self.inner.slot_index as usize)?
                    .get()?;
                self.inner.pool.core.read_nv12_packed(
                    &slot.texture,
                    self.inner.pool.width,
                    self.inner.pool.height,
                )
            })
            .clone()
    }

    #[inline]
    pub(crate) fn same_frame(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
            || (self.pool_id() == other.pool_id()
                && self.slot_index() == other.slot_index()
                && self.ready_value() == other.ready_value())
    }
}

impl fmt::Debug for SharedNv12Handle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SharedNv12Handle")
            .field("device_id", &self.device_id())
            .field("adapter_luid", &format_args!("{:#x}", self.adapter_luid()))
            .field("pool_id", &self.pool_id())
            .field("slot_index", &self.slot_index())
            .field("width", &self.width())
            .field("height", &self.height())
            .field("ready_value", &self.ready_value())
            .finish()
    }
}

/// Returns whether a decoded D3D11 surface and display aperture are eligible for zero-copy shared NV12 export.
fn is_zero_copy_eligible(
    format: DXGI_FORMAT,
    tex_width: u32,
    tex_height: u32,
    crop: (u32, u32, u32, u32),
) -> bool {
    let (x, y, w, h) = crop;
    format == DXGI_FORMAT_NV12
        && w > 0
        && h > 0
        && x.is_multiple_of(2)
        && y.is_multiple_of(2)
        && w.is_multiple_of(2)
        && h.is_multiple_of(2)
        && x.checked_add(w).is_some_and(|r| r <= tex_width)
        && y.checked_add(h).is_some_and(|b| b <= tex_height)
        && (w as usize)
            .checked_mul(h as usize)
            .is_some_and(|pixels| pixels <= super::MAX_PICTURE_PIXELS)
}

/// Extracts `(ID3D11Texture2D, subresource)` from buffer 0 of an `IMFSample` when backed by `IMFDXGIBuffer`.
fn sample_dxgi_texture(sample: &IMFSample) -> Option<(ID3D11Texture2D, u32)> {
    // SAFETY: queries buffer 0 for `IMFDXGIBuffer` and takes ownership of the `AddRef`'d `ID3D11Texture2D`.
    unsafe {
        let buf = sample.GetBufferByIndex(0).ok()?;
        let dxgi_buf = buf.cast::<IMFDXGIBuffer>().ok()?;
        let subresource = dxgi_buf.GetSubresourceIndex().ok()?;
        let mut raw_tex: *mut c_void = std::ptr::null_mut();
        if dxgi_buf
            .GetResource(&ID3D11Texture2D::IID, &mut raw_tex)
            .is_err()
            || raw_tex.is_null()
        {
            return None;
        }
        Some((ID3D11Texture2D::from_raw(raw_tex), subresource))
    }
}

/// Returns true when an HRESULT reports a lost or reset DXGI/D3D11 device.
pub(super) fn is_device_removed(code: HRESULT) -> bool {
    matches!(code, DXGI_ERROR_DEVICE_REMOVED | DXGI_ERROR_DEVICE_RESET)
}

// Field order: per-decoder staging texture and shared pool drop before the shared D3D11 device handle so idle
// `Trim()` sees no lingering surfaces when no UI handles remain.
pub(super) struct D3d11Readback {
    staging: Option<(u32, u32, DXGI_FORMAT, ID3D11Texture2D)>,
    nv12_pool: Option<Arc<SharedNv12Pool>>,
    shared: Arc<SharedDevice>,
}

impl D3d11Readback {
    /// Acquires a handle to the shared D3D11 video device matching `target_luid` (or the default adapter when `None`).
    pub(super) fn open_for_adapter(target_luid: Option<u64>) -> Result<Self> {
        Self::open_in(shared_pool(), target_luid)
    }

    fn open_in(pool: &Arc<DevicePool>, target_luid: Option<u64>) -> Result<Self> {
        Ok(Self {
            staging: None,
            nv12_pool: None,
            shared: pool.acquire(target_luid)?,
        })
    }

    /// Raw `IMFDXGIDeviceManager` pointer value for `MFT_MESSAGE_SET_D3D_MANAGER`.
    pub(super) fn manager_raw(&self) -> usize {
        self.shared.manager.as_raw() as usize
    }

    /// Evicts the cached shared device if `code` or `GetDeviceRemovedReason` indicates a device loss/reset.
    pub(super) fn check_error(&mut self, code: HRESULT) {
        if self.shared.core.check_device_removed(code) {
            tracing::debug!(
                device_id = self.shared.core.id,
                adapter_luid = self.shared.core.adapter_luid,
                hr = ?code,
                "D3D11 video device lost or reset; evicting shared handle"
            );
            self.staging = None;
            self.nv12_pool = None;
        }
    }

    /// Exports buffer 0 of `sample` into a shared zero-copy NV12 slot when eligible, otherwise falls back to reading
    /// back that same D3D11 texture into CPU memory. Returns `Ok(None)` if `sample` is already in CPU memory.
    pub(super) fn export_or_read_sample_nv12(
        &mut self,
        sample: &IMFSample,
        crop: (u32, u32, u32, u32),
        max_bytes: usize,
        read: impl FnOnce(&[u8], u32, u32, u32) -> Result<Picture>,
    ) -> Result<Option<Picture>> {
        let Some((texture, subresource)) = sample_dxgi_texture(sample) else {
            return Ok(None);
        };
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: `texture` is a valid D3D11 surface owned for this call.
        unsafe { texture.GetDesc(&mut desc) };
        let clamped_crop = (
            crop.0,
            crop.1,
            crop.2.min(desc.Width.saturating_sub(crop.0)),
            crop.3.min(desc.Height.saturating_sub(crop.1)),
        );
        if self.shared.core.fences.is_some()
            && is_zero_copy_eligible(desc.Format, desc.Width, desc.Height, clamped_crop)
        {
            let (x, y, w, h) = clamped_crop;
            let need_new_pool = self
                .nv12_pool
                .as_ref()
                .is_none_or(|pool| pool.width != w || pool.height != h);
            if need_new_pool {
                self.nv12_pool = Some(Arc::new(SharedNv12Pool::new(
                    Arc::clone(&self.shared.core),
                    w,
                    h,
                )));
            }
            let src_box = if x == 0 && y == 0 && w == desc.Width && h == desc.Height {
                None
            } else {
                Some(D3D11_BOX {
                    left: x,
                    top: y,
                    front: 0,
                    right: x + w,
                    bottom: y + h,
                    back: 1,
                })
            };
            if let Some(pool) = self.nv12_pool.as_ref() {
                match pool.acquire_and_copy(&texture, subresource, src_box) {
                    Ok(Some(handle)) => {
                        // Drop any transient fallback staging texture once zero-copy succeeds.
                        self.staging = None;
                        return Ok(Some(Picture::gpu_nv12(handle)));
                    }
                    Ok(None) => {
                        // All 8 slots are busy (in-flight on consumer/UI); fall back to CPU staging for this frame.
                    }
                    Err(err) if self.shared.core.is_lost() => {
                        self.staging = None;
                        self.nv12_pool = None;
                        return Err(err);
                    }
                    Err(err) => {
                        tracing::debug!(
                            "D3D11 shared NV12 export failed; falling back to staging readback: {err}"
                        );
                    }
                }
            }
        }
        // SAFETY: `texture` is a valid D3D11 surface owned for the duration of this readback.
        unsafe { self.read_texture(&texture, subresource, max_bytes, read) }.map(Some)
    }

    /// Reads back buffer 0 when `sample` wraps an `IMFDXGIBuffer` (`ID3D11Texture2D`), returning `Ok(None)` if the
    /// sample is already in CPU memory.
    pub(super) fn read_sample_texture<T>(
        &mut self,
        sample: &IMFSample,
        max_bytes: usize,
        read: impl FnOnce(&[u8], u32, u32, u32) -> Result<T>,
    ) -> Result<Option<T>> {
        let Some((texture, subresource)) = sample_dxgi_texture(sample) else {
            return Ok(None);
        };
        // SAFETY: `texture` is a valid D3D11 surface owned for the duration of this readback.
        unsafe { self.read_texture(&texture, subresource, max_bytes, read) }.map(Some)
    }

    unsafe fn read_texture<T>(
        &mut self,
        texture: &ID3D11Texture2D,
        subresource: u32,
        max_bytes: usize,
        read: impl FnOnce(&[u8], u32, u32, u32) -> Result<T>,
    ) -> Result<T> {
        // SAFETY: `texture` is a valid D3D11 surface from `IMFDXGIBuffer`; immediate-context calls are serialized with
        // `context_lock` in addition to `ID3D11Multithread`, and `Map` is always balanced by `Unmap`.
        unsafe {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut desc);
            let pixels = (desc.Width as usize).checked_mul(desc.Height as usize);
            if desc.Width == 0
                || desc.Height == 0
                || pixels.is_none_or(|p| p > super::MAX_PICTURE_PIXELS)
            {
                return Err(Error::failed(
                    "D3D11 output surface has an unsupported size",
                ));
            }
            let need_new = match &self.staging {
                Some((w, h, fmt, _)) => {
                    *w != desc.Width || *h != desc.Height || *fmt != desc.Format
                }
                None => true,
            };
            if need_new {
                // Release the previous staging texture before allocating the replacement to avoid double peak commit.
                self.staging = None;
                let staging_desc = D3D11_TEXTURE2D_DESC {
                    Width: desc.Width,
                    Height: desc.Height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: desc.Format,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_STAGING,
                    BindFlags: 0,
                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                    MiscFlags: 0,
                };
                let mut tex = None;
                if let Err(err) =
                    self.shared
                        .core
                        .device
                        .CreateTexture2D(&staging_desc, None, Some(&mut tex))
                {
                    self.check_error(err.code());
                    return Err(Error::failed(format!("D3D11 staging texture: {err}")));
                }
                let tex = tex.ok_or_else(|| Error::failed("D3D11 staging texture was null"))?;
                self.staging = Some((desc.Width, desc.Height, desc.Format, tex));
            }

            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            let map_result = {
                let (_, _, _, staging) = self
                    .staging
                    .as_ref()
                    .ok_or_else(|| Error::failed("missing staging texture"))?;
                let _ctx_guard = self.shared.core.lock_context();
                self.shared.core.context.CopySubresourceRegion(
                    staging,
                    0,
                    0,
                    0,
                    0,
                    texture,
                    subresource,
                    None,
                );
                self.shared
                    .core
                    .context
                    .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            };
            if let Err(err) = map_result {
                self.check_error(err.code());
                return Err(Error::failed(format!("D3D11 map staging: {err}")));
            }

            struct UnmapGuard<'a> {
                core: &'a D3d11Core,
                tex: &'a ID3D11Texture2D,
            }
            impl Drop for UnmapGuard<'_> {
                fn drop(&mut self) {
                    let _ctx_guard = self.core.lock_context();
                    // SAFETY: balances `Map` above on the same staging texture.
                    unsafe {
                        self.core.context.Unmap(self.tex, 0);
                    }
                }
            }
            let (_, _, _, staging) = self
                .staging
                .as_ref()
                .ok_or_else(|| Error::failed("missing staging texture"))?;
            let _unmap = UnmapGuard {
                core: &self.shared.core,
                tex: staging,
            };
            if mapped.pData.is_null() {
                return Err(Error::failed("D3D11 mapped pointer was null"));
            }
            let row_pitch = mapped.RowPitch as usize;
            let tex_height = desc.Height as usize;
            let total_rows = tex_height.saturating_add(tex_height.div_ceil(2));
            let total_bytes = row_pitch
                .checked_mul(total_rows)
                .ok_or_else(|| Error::failed("D3D11 surface size overflow"))?;
            if total_bytes > max_bytes {
                return Err(Error::failed("D3D11 output surface too large"));
            }
            let bytes = std::slice::from_raw_parts(mapped.pData.cast::<u8>(), total_bytes);
            read(bytes, desc.Width, desc.Height, mapped.RowPitch)
        }
    }

    #[cfg(test)]
    pub(super) fn device_id(&self) -> u64 {
        self.shared.core.id
    }

    pub(super) fn adapter_luid(&self) -> u64 {
        self.shared.core.adapter_luid
    }

    #[cfg(test)]
    fn multithread_protected(&self) -> bool {
        // SAFETY: queries `ID3D11Multithread::GetMultithreadProtected` on a live context/device.
        unsafe {
            self.shared
                .core
                .context
                .cast::<ID3D11Multithread>()
                .or_else(|_| self.shared.core.device.cast::<ID3D11Multithread>())
                .is_ok_and(|mt| mt.GetMultithreadProtected().as_bool())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mfrt::Runtime;
    use windows::Win32::{
        Foundation::E_FAIL,
        Graphics::{
            Direct3D::D3D11_SRV_DIMENSION_TEXTURE2D,
            Dxgi::Common::{DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM},
        },
    };

    fn make_pattern_nv12(width: u32, height: u32) -> Vec<u8> {
        let (w, h) = (width as usize, height as usize);
        let mut data = vec![0u8; w * h + w * (h / 2)];
        for y in 0..h {
            for x in 0..w {
                data[y * w + x] = (16 + ((x * 7 + y * 13) % 220)) as u8;
            }
        }
        let uv_base = w * h;
        for y in 0..h / 2 {
            for x in 0..w / 2 {
                let at = uv_base + y * w + x * 2;
                data[at] = (16 + ((x * 11 + y * 5) % 225)) as u8;
                data[at + 1] = (16 + ((x * 3 + y * 17) % 225)) as u8;
            }
        }
        data
    }

    fn upload_nv12_texture(
        core: &D3d11Core,
        width: u32,
        height: u32,
        packed: &[u8],
    ) -> ID3D11Texture2D {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let init = D3D11_SUBRESOURCE_DATA {
            pSysMem: packed.as_ptr().cast(),
            SysMemPitch: width,
            SysMemSlicePitch: 0,
        };
        let mut tex = None;
        // SAFETY: `packed` holds `width * height * 3 / 2` bytes with row pitch `width`.
        unsafe {
            core.device
                .CreateTexture2D(&desc, Some(&init), Some(&mut tex))
                .expect("source NV12 texture");
        }
        tex.expect("source NV12 texture non-null")
    }

    fn create_consumer_device(target_luid: u64) -> Option<(ID3D11Device, ID3D11DeviceContext)> {
        let levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
        // SAFETY: enumerates DXGI adapters and creates a separate consumer D3D11 device on `target_luid`.
        unsafe {
            let factory = CreateDXGIFactory1::<IDXGIFactory1>().ok()?;
            for index in 0u32.. {
                let Ok(adapter) = factory.EnumAdapters1(index) else {
                    break;
                };
                let Ok(desc) = adapter.GetDesc1() else {
                    continue;
                };
                if pack_luid(desc.AdapterLuid) != target_luid {
                    continue;
                }
                let mut device = None;
                let mut context = None;
                D3D11CreateDevice(
                    &adapter,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    Some(&levels),
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
                .ok()?;
                return Some((device?, context?));
            }
            None
        }
    }

    #[test]
    fn shared_device_reuses_handle_and_trims_when_last_drops() {
        let _runtime = Runtime::open().unwrap();
        let pool = Arc::new(DevicePool::new());
        assert_eq!(pool.active_count(), 0);
        assert!(!pool.has_cached_slot());
        assert_eq!(pool.trim_count(), 0);

        let Ok(first) = D3d11Readback::open_in(&pool, None) else {
            // Headless machines without a hardware D3D11 adapter cleanly skip hardware creation.
            return;
        };
        assert!(first.multithread_protected());
        let first_id = first.device_id();
        let first_mgr = first.manager_raw();
        assert_eq!(pool.active_count(), 1);
        assert!(pool.has_cached_slot());

        let second = D3d11Readback::open_in(&pool, None).unwrap();
        assert_eq!(second.device_id(), first_id);
        assert_eq!(second.manager_raw(), first_mgr);
        assert_eq!(pool.active_count(), 2);

        // Dropping one handle keeps the shared device alive without trimming.
        drop(first);
        assert_eq!(pool.active_count(), 1);
        assert_eq!(pool.trim_count(), 0);

        // Dropping the last handle clears the cache and calls `IDXGIDevice3::Trim()`.
        drop(second);
        assert_eq!(pool.active_count(), 0);
        assert!(!pool.has_cached_slot());
        assert_eq!(pool.trim_count(), 1);

        // Reopening after idle creates a fresh device rather than reusing a dead slot.
        let third = D3d11Readback::open_in(&pool, None).unwrap();
        assert!(third.device_id() > first_id);
        assert_eq!(pool.active_count(), 1);
        drop(third);
        assert_eq!(pool.active_count(), 0);
        assert_eq!(pool.trim_count(), 2);
    }

    #[test]
    fn device_pool_matches_adapter_luid_and_rejects_unknown_luid() {
        let _runtime = Runtime::open().unwrap();
        let pool = Arc::new(DevicePool::new());
        let Ok(default_dev) = D3d11Readback::open_in(&pool, None) else {
            return;
        };
        let default_luid = default_dev.adapter_luid();
        let by_luid = D3d11Readback::open_in(&pool, Some(default_luid)).unwrap();
        assert_eq!(by_luid.device_id(), default_dev.device_id());
        drop(default_dev);
        drop(by_luid);

        // Reverse order: opening by default adapter's explicit LUID still shares with `None`.
        let by_luid_first = D3d11Readback::open_in(&pool, Some(default_luid)).unwrap();
        let default_second = D3d11Readback::open_in(&pool, None).unwrap();
        assert_eq!(by_luid_first.device_id(), default_second.device_id());
        drop(by_luid_first);
        drop(default_second);

        assert!(D3d11Readback::open_in(&pool, Some(0xDEAD_BEEF_CAFE_BABE)).is_err());
    }

    #[test]
    fn device_removed_evicts_only_matching_cached_device() {
        let _runtime = Runtime::open().unwrap();
        let pool = Arc::new(DevicePool::new());
        let Ok(mut first) = D3d11Readback::open_in(&pool, None) else {
            return;
        };
        let first_id = first.device_id();

        // Ordinary errors do not evict a healthy shared device.
        assert!(!is_device_removed(E_FAIL));
        assert!(is_device_removed(DXGI_ERROR_DEVICE_REMOVED));
        assert!(is_device_removed(DXGI_ERROR_DEVICE_RESET));
        first.check_error(E_FAIL);
        assert!(pool.has_cached_slot());
        assert_eq!(
            D3d11Readback::open_in(&pool, None).unwrap().device_id(),
            first_id
        );

        // Device-removed evicts the cached slot so the next open allocates a replacement device.
        first.check_error(DXGI_ERROR_DEVICE_REMOVED);
        assert!(!pool.has_cached_slot());

        let mut replacement = D3d11Readback::open_in(&pool, None).unwrap();
        let replacement_id = replacement.device_id();
        assert!(replacement_id > first_id);
        assert!(pool.has_cached_slot());

        // Stale reset notification or drop from the old handle must NOT evict the newer replacement device.
        first.check_error(DXGI_ERROR_DEVICE_RESET);
        drop(first);
        assert!(pool.has_cached_slot());
        assert_eq!(
            D3d11Readback::open_in(&pool, None).unwrap().device_id(),
            replacement_id
        );

        replacement.check_error(DXGI_ERROR_DEVICE_RESET);
        assert!(!pool.has_cached_slot());
        drop(replacement);
    }

    #[test]
    fn shared_device_works_across_threads_and_trims_on_other_thread() {
        let pool = Arc::new(DevicePool::new());
        let runtime = Runtime::open().unwrap();
        let Ok(first) = D3d11Readback::open_in(&pool, None) else {
            return;
        };
        let first_id = first.device_id();
        let (tx, rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let worker_pool = Arc::clone(&pool);
        let handle = std::thread::spawn(move || {
            let _worker_rt = Runtime::open().unwrap();
            let second = D3d11Readback::open_in(&worker_pool, None).unwrap();
            assert_eq!(second.device_id(), first_id);
            assert_eq!(worker_pool.active_count(), 2);
            tx.send(()).unwrap();
            done_rx.recv().unwrap();
            // Worker now holds the sole remaining reference and performs the idle trim on drop.
            assert_eq!(worker_pool.active_count(), 1);
            drop(second);
        });
        rx.recv().unwrap();
        drop(first);
        drop(runtime);
        assert_eq!(pool.trim_count(), 0);
        done_tx.send(()).unwrap();
        handle.join().unwrap();
        assert_eq!(pool.active_count(), 0);
        assert!(!pool.has_cached_slot());
        assert_eq!(pool.trim_count(), 1);
    }

    #[test]
    fn shared_nv12_cross_device_fence_sync_and_cpu_parity() {
        let _runtime = Runtime::open().unwrap();
        let pool = Arc::new(DevicePool::new());
        let Ok(producer) = D3d11Readback::open_in(&pool, None) else {
            eprintln!("SKIP: no hardware D3D11 adapter");
            return;
        };
        if producer.shared.core.fences.is_none() {
            eprintln!("SKIP: hardware D3D11 adapter lacks ID3D11Device5 shared fence support");
            return;
        }
        let luid = producer.adapter_luid();
        let Some((consumer_dev, consumer_ctx)) = create_consumer_device(luid) else {
            eprintln!("SKIP: could not open second consumer D3D11 device on LUID {luid:#x}");
            return;
        };
        let (Ok(dev1), Ok(dev5), Ok(ctx4)) = (
            consumer_dev.cast::<ID3D11Device1>(),
            consumer_dev.cast::<ID3D11Device5>(),
            consumer_ctx.cast::<ID3D11DeviceContext4>(),
        ) else {
            eprintln!("SKIP: consumer D3D11 device lacks ID3D11Device1/5 or Context4");
            return;
        };

        let (src_w, src_h) = (160u32, 112u32);
        let (crop_x, crop_y, crop_w, crop_h) = (16u32, 12u32, 128u32, 96u32);
        let src_bytes = make_pattern_nv12(src_w, src_h);
        let src_tex = upload_nv12_texture(&producer.shared.core, src_w, src_h, &src_bytes);

        let nv12_pool = Arc::new(SharedNv12Pool::new(
            Arc::clone(&producer.shared.core),
            crop_w,
            crop_h,
        ));
        let src_box = D3D11_BOX {
            left: crop_x,
            top: crop_y,
            front: 0,
            right: crop_x + crop_w,
            bottom: crop_y + crop_h,
            back: 1,
        };
        let handle = nv12_pool
            .acquire_and_copy(&src_tex, 0, Some(src_box))
            .expect("acquire_and_copy succeeded")
            .expect("slot allocated");
        assert_eq!((handle.width(), handle.height()), (crop_w, crop_h));
        assert_eq!(handle.slot_index(), 0);
        assert_eq!(handle.ready_value(), 1);
        assert_ne!(handle.texture_nt_handle(), 0);
        assert_ne!(handle.ready_fence_nt_handle(), 0);
        assert_ne!(handle.release_fence_nt_handle(), 0);

        // Build expected tightly packed cropped NV12 bytes on CPU.
        let mut expected = Vec::with_capacity((crop_w * crop_h * 3 / 2) as usize);
        let (sw, sh) = (src_w as usize, src_h as usize);
        let (cx, cy, cw, ch) = (
            crop_x as usize,
            crop_y as usize,
            crop_w as usize,
            crop_h as usize,
        );
        pack_plane(&mut expected, &src_bytes[cy * sw + cx..], sw, cw, ch).unwrap();
        pack_plane(
            &mut expected,
            &src_bytes[sw * sh + (cy / 2) * sw + cx..],
            sw,
            cw,
            ch / 2,
        )
        .unwrap();

        // Cross-device open, SRV creation (R8_UNORM + R8G8_UNORM), Wait(ready), copy, Signal(release).
        let consumer_bytes = unsafe {
            let mut ready_fence: Option<ID3D11Fence> = None;
            dev5.OpenSharedFence(
                HANDLE(handle.ready_fence_nt_handle() as *mut c_void),
                &mut ready_fence,
            )
            .expect("OpenSharedFence(ready)");
            let ready_fence = ready_fence.expect("ready fence non-null");
            let mut release_fence: Option<ID3D11Fence> = None;
            dev5.OpenSharedFence(
                HANDLE(handle.release_fence_nt_handle() as *mut c_void),
                &mut release_fence,
            )
            .expect("OpenSharedFence(release)");
            let release_fence = release_fence.expect("release fence non-null");
            let opened: ID3D11Texture2D = dev1
                .OpenSharedResource1(HANDLE(handle.texture_nt_handle() as *mut c_void))
                .expect("OpenSharedResource1(nv12)");
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            opened.GetDesc(&mut desc);
            assert_eq!(desc.Format, DXGI_FORMAT_NV12);
            assert_eq!((desc.Width, desc.Height), (crop_w, crop_h));
            assert_ne!(desc.BindFlags & D3D11_BIND_SHADER_RESOURCE.0 as u32, 0);
            assert_eq!(desc.BindFlags & D3D11_BIND_DECODER.0 as u32, 0);
            assert_eq!(
                desc.MiscFlags & D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX.0 as u32,
                0
            );

            // Verify both NV12 plane SRVs succeed with zero HLSL changes.
            let y_srv_desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R8_UNORM,
                ViewDimension: D3D11_SRV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_SRV {
                        MostDetailedMip: 0,
                        MipLevels: 1,
                    },
                },
            };
            let uv_srv_desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R8G8_UNORM,
                ViewDimension: D3D11_SRV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_SRV {
                        MostDetailedMip: 0,
                        MipLevels: 1,
                    },
                },
            };
            let mut y_srv = None;
            let mut uv_srv = None;
            consumer_dev
                .CreateShaderResourceView(&opened, Some(&y_srv_desc), Some(&mut y_srv))
                .expect("Y R8_UNORM SRV");
            consumer_dev
                .CreateShaderResourceView(&opened, Some(&uv_srv_desc), Some(&mut uv_srv))
                .expect("UV R8G8_UNORM SRV");
            assert!(y_srv.is_some() && uv_srv.is_some());

            let staging_desc = D3D11_TEXTURE2D_DESC {
                Width: crop_w,
                Height: crop_h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_NV12,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
            };
            let mut staging = None;
            consumer_dev
                .CreateTexture2D(&staging_desc, None, Some(&mut staging))
                .expect("consumer staging");
            let staging = staging.unwrap();

            ctx4.Wait(&ready_fence, handle.ready_value())
                .expect("Wait(ready_fence)");
            consumer_ctx.CopySubresourceRegion(&staging, 0, 0, 0, 0, &opened, 0, None);
            let rel = handle.next_release_value();
            ctx4.Signal(&release_fence, rel)
                .expect("Signal(release_fence)");
            handle.mark_released(rel);
            consumer_ctx.Flush();

            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            consumer_ctx
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .expect("Map(consumer staging)");
            let stride = mapped.RowPitch as usize;
            let raw = std::slice::from_raw_parts(mapped.pData.cast::<u8>(), stride * (ch + ch / 2));
            let mut out = Vec::with_capacity(expected.len());
            pack_plane(&mut out, raw, stride, cw, ch).unwrap();
            pack_plane(&mut out, &raw[stride * ch..], stride, cw, ch / 2).unwrap();
            consumer_ctx.Unmap(&staging, 0);
            out
        };

        let cpu_fallback = handle.to_cpu_nv12().expect("to_cpu_nv12");
        assert_eq!(
            consumer_bytes, expected,
            "cross-device NV12 matches source crop"
        );
        assert_eq!(
            &*cpu_fallback,
            expected.as_slice(),
            "to_cpu_nv12 matches source crop"
        );
        // Second call hits the cached OnceLock (same Arc allocation).
        let cpu_cached = handle.to_cpu_nv12().expect("cached to_cpu_nv12");
        assert!(Arc::ptr_eq(&cpu_fallback, &cpu_cached));
        eprintln!(
            "PASS [REAL HW]: cross-device NV12 fence sync & parity verified on LUID {luid:#x} ({crop_w}x{crop_h} crop from {src_w}x{src_h}, {} bytes exact match)",
            expected.len()
        );
    }

    #[test]
    fn shared_nv12_handle_outlives_shared_device_and_mf_shutdown() {
        let pool = Arc::new(DevicePool::new());
        let runtime = Runtime::open().unwrap();
        let Ok(producer) = D3d11Readback::open_in(&pool, None) else {
            return;
        };
        if producer.shared.core.fences.is_none() {
            return;
        }
        let pattern = make_pattern_nv12(32, 16);
        let src_tex = upload_nv12_texture(&producer.shared.core, 32, 16, &pattern);
        let nv12_pool = Arc::new(SharedNv12Pool::new(
            Arc::clone(&producer.shared.core),
            32,
            16,
        ));
        let handle = nv12_pool
            .acquire_and_copy(&src_tex, 0, None)
            .unwrap()
            .unwrap();
        let handle_clone = handle.clone();
        drop(src_tex);
        drop(nv12_pool);

        // Dropping `producer` drops `SharedDevice` (`IMFDXGIDeviceManager`) BEFORE `MFShutdown`, while `D3d11Core`
        // stays alive solely through the `SharedNv12Handle` leases.
        drop(producer);
        assert_eq!(pool.manager_drop_count(), 1);
        assert_eq!(pool.trim_count(), 0);
        assert!(!pool.has_cached_slot());

        // Shut down Media Foundation on this thread.
        drop(runtime);

        // Drop the surviving handles on a plain thread with no MF runtime; readback still works and `Trim()` runs
        // without touching `IMFDXGIDeviceManager`.
        let expected = pattern.clone();
        std::thread::spawn(move || {
            let bytes = handle.to_cpu_nv12().expect("readback after MFShutdown");
            assert_eq!(&*bytes, expected.as_slice());
            drop(handle);
            drop(handle_clone);
        })
        .join()
        .unwrap();

        assert_eq!(pool.manager_drop_count(), 1);
        assert_eq!(pool.trim_count(), 1);
    }

    #[test]
    fn shared_nv12_pool_reuse_exhaustion_odd_crop_and_undrawn_drop() {
        // Eligibility checks for odd origins / odd dimensions / non-NV12 formats.
        assert!(is_zero_copy_eligible(
            DXGI_FORMAT_NV12,
            64,
            48,
            (0, 0, 64, 48)
        ));
        assert!(is_zero_copy_eligible(
            DXGI_FORMAT_NV12,
            64,
            48,
            (2, 4, 32, 16)
        ));
        assert!(!is_zero_copy_eligible(
            DXGI_FORMAT_NV12,
            64,
            48,
            (1, 0, 32, 16)
        ));
        assert!(!is_zero_copy_eligible(
            DXGI_FORMAT_NV12,
            64,
            48,
            (0, 1, 32, 16)
        ));
        assert!(!is_zero_copy_eligible(
            DXGI_FORMAT_NV12,
            64,
            48,
            (0, 0, 31, 16)
        ));
        assert!(!is_zero_copy_eligible(
            DXGI_FORMAT_NV12,
            64,
            48,
            (0, 0, 32, 15)
        ));
        assert!(!is_zero_copy_eligible(
            DXGI_FORMAT_R8_UNORM,
            64,
            48,
            (0, 0, 32, 16)
        ));

        let _runtime = Runtime::open().unwrap();
        let pool = Arc::new(DevicePool::new());
        let Ok(producer) = D3d11Readback::open_in(&pool, None) else {
            return;
        };
        if producer.shared.core.fences.is_none() {
            return;
        }
        let pattern = make_pattern_nv12(32, 16);
        let src_tex = upload_nv12_texture(&producer.shared.core, 32, 16, &pattern);
        let nv12_pool = Arc::new(SharedNv12Pool::new(
            Arc::clone(&producer.shared.core),
            32,
            16,
        ));

        // 1. Undrawn frame drop frees slot 0 immediately without waiting on release_fence.
        let h0 = nv12_pool
            .acquire_and_copy(&src_tex, 0, None)
            .unwrap()
            .unwrap();
        assert_eq!(h0.slot_index(), 0);
        drop(h0);
        let h0_reused = nv12_pool
            .acquire_and_copy(&src_tex, 0, None)
            .unwrap()
            .unwrap();
        assert_eq!(h0_reused.slot_index(), 0);
        drop(h0_reused);

        // 2. Drawn slot with unsignaled release fence value is NOT overwritten until fence completes.
        let fenced = nv12_pool
            .acquire_and_copy(&src_tex, 0, None)
            .unwrap()
            .unwrap();
        assert_eq!(fenced.slot_index(), 0);
        let wait_val = fenced.next_release_value();
        fenced.mark_released(wait_val);
        drop(fenced);
        let next = nv12_pool
            .acquire_and_copy(&src_tex, 0, None)
            .unwrap()
            .unwrap();
        assert_eq!(
            next.slot_index(),
            1,
            "slot 0 stays protected until release fence completes"
        );
        drop(next);

        // Signal the release fence so slot 0 completes, then verify reuse.
        if let Some(fences) = producer.shared.core.fences.as_ref() {
            let _g = producer.shared.core.lock_context();
            unsafe {
                fences.context4.Signal(&fences.release, wait_val).unwrap();
                producer.shared.core.context.Flush();
            }
            for _ in 0..200 {
                if unsafe { fences.release.GetCompletedValue() } >= wait_val {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
        let reused_after_signal = nv12_pool
            .acquire_and_copy(&src_tex, 0, None)
            .unwrap()
            .unwrap();
        assert_eq!(reused_after_signal.slot_index(), 0);
        drop(reused_after_signal);

        // 3. Holding all 8 slots exhausts the pool cleanly (`Ok(None)` -> CPU fallback).
        let mut held = Vec::new();
        for expected_slot in 0..MAX_SHARED_NV12_SLOTS as u32 {
            let h = nv12_pool
                .acquire_and_copy(&src_tex, 0, None)
                .unwrap()
                .expect("slot within 8-slot cap");
            assert_eq!(h.slot_index(), expected_slot);
            held.push(h);
        }
        assert!(
            nv12_pool
                .acquire_and_copy(&src_tex, 0, None)
                .unwrap()
                .is_none(),
            "9th concurrent slot must return None for CPU fallback"
        );
        // Cloning keeps the slot pinned until the last clone drops.
        let clone_of_3 = held[3].clone();
        held.remove(3);
        assert!(
            nv12_pool
                .acquire_and_copy(&src_tex, 0, None)
                .unwrap()
                .is_none()
        );
        drop(clone_of_3);
        let reclaimed = nv12_pool
            .acquire_and_copy(&src_tex, 0, None)
            .unwrap()
            .expect("slot 3 reclaimed after last clone dropped");
        assert_eq!(reclaimed.slot_index(), 3);
    }

    #[test]
    fn max_output_bytes_covers_8k_nv12() {
        const {
            assert!(MAX_OUTPUT_BYTES == 64 * 1024 * 1024);
            assert!(7680 * 4320 * 3 / 2 <= MAX_OUTPUT_BYTES);
        }
    }
}
