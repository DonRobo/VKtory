# Linux code inside Wine/Proton

## Current state (2026-11-27)

- Settled: all Linux work (mmap, ioctl, Vulkan) runs in a Wine unix library loaded by name
  (class 1002), with no Wine headers; umem and vkback share one Vulkan device there.
- Settled: Wine's MEM_DECOMMIT/MEM_RELEASE would clobber umem mappings, so victory-hle's xmem
  hooks keep Wine off umem ranges.
- Settled (2026-11-27): no thread may be inside a unix call when the process ends, or Rust aborts
  with "panic in a function that cannot unwind" (section below); every call goes through
  `victory_gpu::unixgate`.
- Open: wineserver at 100 % CPU while the world streams in (one observation, *inconclusive*).
- Related: Wine's windows and X errors for the presenter in present.md; sharing memory with
  winevulkan/vkd3d (KMT import) in vkd3d-fork.md.

## Calling Linux code from the PE side (2026-11-26, solid)

- **Proton traps raw syscalls from PE code** (status 0xC0000005). A PE-side
  `mmap` or `ioctl` doesn't work, so all Linux work goes through a unix library.
- A Wine unix library works under Proton Experimental 11 with **no Wine headers
  and no builtin DLL**. The PE side calls `NtQueryVirtualMemory` with class 1002
  (MemoryWineLoadUnixLibByName) and the `.so` path, then calls through
  `__wine_unix_call_dispatcher`. Crates: `greenfield/wine` (umem-unix, umem-pe).
- It is thread-safe from 8 PE threads at once (umem stress test).
- A unix library can own its own Vulkan device next to vkd3d's. For the Vulkan
  backend, umem and vkback must share ONE device, so the GPU can read umem
  allocations directly.

## Wine habits that break our mappings (2026-11-26, solid)

- GPU memory mapped over Wine-committed ranges survives file I/O, VirtualProtect
  and VirtualFree in a test exe (probe `wine-alias`).
- But in the game, **Wine's MEM_DECOMMIT/MEM_RELEASE clobber our mappings.** The
  fix is to hook the title's paths in `victory-hle` xmem.rs (`XMemVirtualAlloc`,
  `title_virtual_free`, `XMemMapPhysicalPages`), so Wine never touches umem
  ranges.
- wineserver handles file access. While the world streams in, it can sit at 100%
  CPU, and the game waits on it (seen 2026-11-26 in the first minutes of the
  world). *Inconclusive*: it coincided with RAM pressure and a backup.

## vkd3d-proton under a throwaway prefix (2026-11-26)

- vkd3d-proton DLLs go into the prefix's system32, with
  `WINEDLLOVERRIDES="d3d12,d3d12core,dxgi,d3d11,d3d10core=n,b"`. Without DXVK's
  dxgi as well, vkd3d can't find d3d12core.

## Process end with a thread inside a unix call (2026-11-27, *solid*: backtrace c1, fix 0ad9ca67)

- Symptom: closing the window (port2 vk35) and every title crash (vk38, perf5 b-85a6021f, correct/c1)
  ended with `panic in a function that cannot unwind` and an abort, with no panic message before it.
- `RUST_BACKTRACE=1` (correct/c1): `panic_cannot_unwind` <- `vkback_unix::live_done` <-
  `__wine_unix_call_dispatcher` <- `start_thread`. When the process ends, Wine ends each thread with a
  forced unwind (`pthread_exit`). A PE thread that is inside a unix call (the fence watcher waits up to
  50 ms in `live_done`) unwinds into the library's `extern "C"` entry, which cannot unwind: abort.
  Runs ended by `timeout` (SIGTERM, EXIT 143) never showed it: only the title's own ends do.
- Not the fix: `extern "C-unwind"` entries. Forced unwinding through frames with destructors or
  `catch_unwind` (both are in the entries) is undefined behaviour in Rust.
- Fix (greenfield/correctness 0ad9ca67): `victory_gpu::unixgate::dispatch` counts calls under way and
  refuses new ones once `close()` ran; `close()` waits up to 2 s for those under way. Called on every
  way out: the title's TerminateProcess of itself, its unhandled-exception filter, CRT abort/terminate,
  lifecycle `end`, d3d12x device removed, and the CRT's exit before the loader ends the other threads
  (`victory_loader::before_threads_end`). Not covered: the loader's `end_process` after its 5 s
  deadline. Any new PE client of a unix library must call through `unixgate::dispatch`.
- Tool: `<scratch>/correct/tools/close-window.py <substring>` sends WM_DELETE_WINDOW (python-xlib;
  xdotool/wmctrl are not installed), so a run can end through the title's own close path.
