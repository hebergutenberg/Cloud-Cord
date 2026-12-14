//! The machine's graphics adapters, for the Clips hardware classification (`classifyAndApplyHardware` of module
//! 516130 reads each GPU's vendor, memory and whether it is a hybrid integrated one).
#![allow(unsafe_code)]

/// One adapter as DXGI describes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gpu {
    /// The PCI vendor id (`0x10de` NVIDIA, `0x1002` AMD, `0x8086` Intel).
    pub vendor_id: u32,
    /// Memory of its own, in bytes (`DedicatedVideoMemory`); an integrated GPU has little or none.
    pub dedicated_memory: u64,
    /// The software rasteriser (Microsoft Basic Render Driver).
    pub software: bool,
}

/// Every adapter DXGI lists, empty when they cannot be read.
#[cfg(windows)]
pub fn gpus() -> Vec<Gpu> {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1,
    };
    // SAFETY: a factory is created and only queried; every adapter it returns is released when dropped.
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for index in 0.. {
        // SAFETY: as above; the enumeration ends with DXGI_ERROR_NOT_FOUND.
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(index) }) else {
            break;
        };
        // SAFETY: plain query of a live adapter.
        if let Ok(desc) = unsafe { adapter.GetDesc1() } {
            out.push(Gpu {
                vendor_id: desc.VendorId,
                dedicated_memory: desc.DedicatedVideoMemory as u64,
                software: desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0,
            });
        }
    }
    out
}

#[cfg(not(windows))]
pub fn gpus() -> Vec<Gpu> {
    Vec::new()
}
