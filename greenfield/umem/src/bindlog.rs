//! Sparse bind log (`UMEM_BINDLOG=<file>`): one line per queued bind or unbind of a title range
//! (`ns bind|unbind start len`, CLOCK_MONOTONIC, hex range) and one per completed flush
//! (`ns flushed <buffers> n=<flush> after=<reader value> binds=<queued>-><sent>`; since the binds are ordered on
//! the GPU (`binds`), a line marks when the flush was queued, not when it ran), written at each flush so the lines survive a device loss.
//!
//! With the log on, the device also reports every GPU virtual address range it maps or unmaps
//! (VK_EXT_device_address_binding_report, the standard tool for page faults, rule 19):
//! `ns va bind|unbind base len <object type> <handle>` for every object of the device (vkback's
//! images and buffers too), and umem's chunks are named (`ns chunk new|dead id n mem buf da size kind`).
//! A kernel fault address is a 48-bit VA: compare it with `base & 0xffff_ffff_ffff`. The sparse
//! windows sit at title address + `device_bias` (0xffff_e000_0000_0000 on RADV with
//! `BIAS_REQUEST`), so a fault at 0x8xxx_xxxx_xxxx is not a title page (devlost-3, 2026-11-27).
//!
//! Owner: the gpu-perf agent (device losses 2026-11-27: TCP read permission faults at title
//! addresses in the sparse windows, <scratch>/devlost). Reason: match a fault address and its
//! kernel timestamp (`journalctl -k -o short-monotonic`) to the last binds of that page. Remove
//! when the fault is explained.

use ash::vk;
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Mutex, OnceLock};

/// The buffer is filled under a short lock on the caller's thread; the file is written by one
/// dedicated thread. A slow disk therefore costs log lines, never a frame (rule 31).
struct Log {
    buffer: Mutex<Vec<u8>>,
    writer: Mutex<Sender<Vec<u8>>>,
    dropped: AtomicU64,
}

impl Log {
    /// Hands a full buffer to the writer without waiting on IO. Overflow is counted, not waited on.
    fn send(&self, buf: Vec<u8>) {
        let tx = crate::lockwait::lock(&self.writer).unwrap_or_else(|p| p.into_inner());
        if tx.send(buf).is_err() {
            self.dropped.fetch_add(1, Relaxed);
        }
    }

    /// One line; the caller keeps no file lock. Flushes a full buffer to the writer.
    fn line(&self, text: std::fmt::Arguments) {
        let mut g = crate::lockwait::lock(&self.buffer).unwrap_or_else(|p| p.into_inner());
        let _ = writeln!(g, "{} {text}", now_ns());
        if g.len() >= 64 << 10 {
            self.send(std::mem::take(&mut *g));
        }
    }

    /// Sends what has been buffered (called at each bind flush so lines survive a device loss).
    fn flush(&self) {
        let mut g = crate::lockwait::lock(&self.buffer).unwrap_or_else(|p| p.into_inner());
        if !g.is_empty() {
            self.send(std::mem::take(&mut *g));
        }
    }
}

static LOG: OnceLock<Option<Log>> = OnceLock::new();

fn log() -> Option<&'static Log> {
    LOG.get_or_init(|| {
        let p = std::env::var_os("UMEM_BINDLOG")?;
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(p).ok()?;
        let (tx, rx) = channel::<Vec<u8>>();
        std::thread::Builder::new().name("umem-bindlog".into()).spawn(move || {
            for buf in rx {
                let _ = f.write_all(&buf);
            }
            let _ = f.flush();
        }).ok()?;
        Some(Log { buffer: Mutex::new(Vec::new()), writer: Mutex::new(tx), dropped: AtomicU64::new(0) })
    })
    .as_ref()
}

/// Buffers handed to the writer that it could not take (the writer has exited).
pub fn dropped() -> u64 {
    log().map_or(0, |l| l.dropped.load(Relaxed))
}

fn now_ns() -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}

/// The log is on (`UMEM_BINDLOG`): `Memory::new` then turns on the address binding report.
pub fn on() -> bool { log().is_some() }

/// One line (`ns <text>`); written out once 64 KiB are buffered, besides at each flush.
pub fn line(text: std::fmt::Arguments) {
    if let Some(l) = log() {
        l.line(text);
    }
}

/// Debug-utils callback for VK_EXT_device_address_binding_report: one `va` line per report.
///
/// # Safety
///
/// Vulkan calls this with a `data` pointer valid for the duration of the callback, and its `p_next`
/// chain following the `VkBaseInStructure` rules. The function reads only within that call.
pub(crate) unsafe extern "system" fn va_report(_sev: vk::DebugUtilsMessageSeverityFlagsEXT, ty: vk::DebugUtilsMessageTypeFlagsEXT,
    data: *const vk::DebugUtilsMessengerCallbackDataEXT<'_>, _user: *mut std::ffi::c_void) -> vk::Bool32 {
    if !ty.contains(vk::DebugUtilsMessageTypeFlagsEXT::DEVICE_ADDRESS_BINDING) || data.is_null() { return vk::FALSE; }
    // SAFETY: Vulkan keeps `data` valid for this call and the null check above has passed.
    let d = unsafe { &*data };
    let mut p = d.p_next as *const vk::BaseInStructure<'_>;
    // SAFETY: `p` is null or a valid chain node owned by `data`, valid for this call; each step is
    // checked for null before the next dereference.
    while !p.is_null() && unsafe { (*p).s_type != vk::StructureType::DEVICE_ADDRESS_BINDING_CALLBACK_DATA_EXT } { p = unsafe { (*p).p_next }; }
    if p.is_null() { return vk::FALSE; }
    // SAFETY: `p` was found in `data`'s valid chain and names the binding-report struct type.
    let b = unsafe { &*(p as *const vk::DeviceAddressBindingCallbackDataEXT<'_>) };
    // SAFETY: `p_objects` is non-null and `object_count > 0`, so Vulkan supplies at least one object.
    let (oty, h) = if d.object_count > 0 && !d.p_objects.is_null() { unsafe { ((*d.p_objects).object_type, (*d.p_objects).object_handle) } } else { (vk::ObjectType::UNKNOWN, 0) };
    let kind = if b.binding_type == vk::DeviceAddressBindingTypeEXT::BIND { "bind" } else { "unbind" };
    let internal = if b.flags.contains(vk::DeviceAddressBindingFlagsEXT::INTERNAL_OBJECT) { " internal" } else { "" };
    let th = std::thread::current();
    let th = th.name().unwrap_or("?");
    line(format_args!("va {kind} {:#x} {:#x} {oty:?} {h:#x}{internal} thread={th}", b.base_address, b.size));
    vk::FALSE
}

/// The messengers made by `attach`, by instance handle, destroyed by `detach` before the instance.
static MESSENGERS: Mutex<Vec<(u64, ash::ext::debug_utils::Instance, vk::DebugUtilsMessengerEXT)>> = Mutex::new(Vec::new());

/// Registers `va_report` on an instance made with VK_EXT_debug_utils.
///
/// # Safety
///
/// `entry` and `instance` must be valid for as long as the messenger lives; `detach` destroys it
/// before the instance is dropped.
pub(crate) unsafe fn attach(entry: &ash::Entry, instance: &ash::Instance) {
    let du = ash::ext::debug_utils::Instance::new(entry, instance);
    let ci = vk::DebugUtilsMessengerCreateInfoEXT::default()
        .message_severity(vk::DebugUtilsMessageSeverityFlagsEXT::INFO | vk::DebugUtilsMessageSeverityFlagsEXT::VERBOSE
            | vk::DebugUtilsMessageSeverityFlagsEXT::WARNING | vk::DebugUtilsMessageSeverityFlagsEXT::ERROR)
        .message_type(vk::DebugUtilsMessageTypeFlagsEXT::DEVICE_ADDRESS_BINDING)
        .pfn_user_callback(Some(va_report));
    // SAFETY: the instance is valid per this function's contract and the callback keeps to its own
    // contract; `None` for the allocation callbacks uses the instance's allocator.
    if let Ok(m) = unsafe { du.create_debug_utils_messenger(&ci, None) } {
        crate::lockwait::lock(&MESSENGERS).unwrap_or_else(|p| p.into_inner()).push((vk::Handle::as_raw(instance.handle()), du, m));
    }
}

/// # Safety
///
/// `instance` must be the one `attach` registered on, and still valid while this runs: the
/// messengers destroyed here belong to it. Call it before the instance is dropped.
pub(crate) unsafe fn detach(instance: &ash::Instance) {
    let raw = vk::Handle::as_raw(instance.handle());
    let mut v = crate::lockwait::lock(&MESSENGERS).unwrap_or_else(|p| p.into_inner());
    v.retain(|(i, du, m)| {
        if *i == raw {
            // SAFETY: `du` and `m` were made by `attach` on this instance, and the MESSENGERS lock
            // is held, so this is the only destroy of `m`.
            unsafe { du.destroy_debug_utils_messenger(*m, None) };
            false
        } else { true }
    });
}

pub(crate) fn bind(start: u64, len: u64, bound: bool) {
    if let Some(l) = log() {
        l.line(format_args!("{} {start:#x} {len:#x}", if bound { "bind" } else { "unbind" }));
    }
}

/// A queued bind or unbind of exactly `[start, start + len)` was replaced by the next one
/// (`binds::coalesce`): it never reaches the GPU.
pub(crate) fn coalesced(start: u64, len: u64) {
    line(format_args!("coalesced {start:#x} {len:#x}"));
}

/// `number`: the flush's value on umem's bind timeline; `after`: the reader timeline value it waits
/// for (0: none), so a fault can be placed against the work the unbind waited on (`binds`);
/// `queued`/`sent`: the binds queued and the SparseMemoryBinds sent after merging (`binds::merge`).
pub(crate) fn flushed(buffers: usize, number: u64, after: u64, queued: usize, sent: usize) {
    if let Some(l) = log() {
        l.line(format_args!("flushed {buffers} n={number} after={after} binds={queued}->{sent}"));
        l.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn test_log() -> (Log, std::sync::mpsc::Receiver<Vec<u8>>) {
        let (tx, rx) = channel();
        (Log { buffer: Mutex::new(Vec::new()), writer: Mutex::new(tx), dropped: AtomicU64::new(0) }, rx)
    }

    #[test]
    fn a_slow_writer_does_not_hold_up_a_line() {
        let (l, rx) = test_log();
        let w = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            let _ = rx.recv();
        });
        let t = Instant::now();
        l.line(format_args!("bind 0x1000 0x100"));
        l.flush();
        assert!(t.elapsed() < Duration::from_millis(100), "line blocked on the writer for {:?}", t.elapsed());
        w.join().unwrap();
    }

    #[test]
    fn a_gone_writer_counts_the_drop() {
        let (l, rx) = test_log();
        drop(rx);
        l.send(vec![1, 2, 3]);
        assert_eq!(l.dropped.load(Relaxed), 1);
    }
}
