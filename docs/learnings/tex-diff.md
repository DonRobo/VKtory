# Texture fills: vkback against the D3D12 path, texel by texel (tex-diff, 2026-11-27)

## Current state

- **vkback's texture fills match the D3D12 path's, except one class that is now fixed.** On capture
  rec5 (presents 1-3, 763 textures, 591 title-filled), all 1,696 comparisons (texture x first level a
  view starts at, or any other level x GPU/CPU fill path) give the same texels after the fix. Before it,
  the only differences were 15 comparisons on 2 textures, all one class (below). Measured with the tool,
  no GPU run.
- **Class fixed: 1- and 2-byte formats with a full mip chain were never filled.** Their small levels have
  detile runs that are not 4-byte multiples. detile.comp copies words, so `gpu_fill_prepare` refused the
  whole shape. The texture stayed clear (zeros), with only the note "texture without contents (title memory
  unreadable or unchanged)" (291 in verify/r1) and "texture runs not 4-byte aligned (no GPU fill)", which is
  counted once per shape (2 in r1). `vk-texdiff --shapes`: **every** R8, R8G8, R16, R16F, R16_UINT, B5G6R5,
  B5G5R5A1 and B4G4R4A4 texture with a full chain hits this, in every swizzle mode the title uses (linear,
  256B_D, 4KB_S, 64KB_S, 64KB_D) and at every size from 1x1 to 4096x4096. 4-, 8- and 16-byte formats and BC
  are unaffected. Fix: greenfield/tex-diff c277ade1. Before/after:
  `<scratch>/tex-diff/gpu-0-first0-m0-256x256-f61-before-after.png` (rec5 placed 0xb45fbc000, 256x256 R8,
  9 levels: clear on the left, the D3D12 path's and now vkback's on the right).
- **Not the cause of "mostly fucked up" world textures on its own** (an inference: zeros make materials
  dark or flat, not garbled). The fill logic is otherwise identical to the D3D12 path's, so whatever
  garbles textures lies outside the fill: refresh and staleness (texwatch), slot and descriptor lifetime
  (rule 24), residency let-go and re-fill, samplers, or the title memory itself at fill time. None of that
  is in a 3-present capture. Next lead: texcheck (`<shot>.texcheck`) in a world run, plus a RenderDoc frame
  of a garbled surface.

## The tool: `vk-texdiff` (greenfield/vkback/src/bin, 20385b5e)

`vk-texdiff <capture> [--presents N] [--dump DIR] [--per-class K]`, 16 s on rec5. `--shapes` lists the
shapes the GPU fill refuses.

- vkback side: frame `TextureInfo` (texture.rs and the tiling.rs addrlib copy); the GPU fill (`hold_from`,
  then `detile_runs` copied the way detile.comp copies them, plus the byte runs); the CPU fill for memory
  outside umem (live.rs `provide`: the whole texture detiled, levels from the image's first on); the image's
  first level (`base_level`, placed textures only); fmt.rs image and view formats; viewdesc.rs `components`.
- D3D12 side, mirrored from source in the tool's `d3d12` module: victory-gpu resource.rs `texture_layout`
  (:152), `fills` (:1559), `read_from` (:1324), `base_level` (:1336), `pc_format` (:245); texture.rs
  `staging` (:1845) and `Staging::detile` (:1500: levels it does not hold are zeros; 256-byte footprint rows)
  over victory-formats' detile; vkd3d-proton's DXGI table (utils.c:48-168) and view swizzles
  (resource.c:5590-5730).
- Title memory is read at the window start (memory.bin). host.bin cannot serve as ground truth for
  title-filled textures: the capture writes only host-written textures there (capture branch
  resource.rs:1583 `host_only`).

## Classes found on rec5, with counts (r2: after the fix)

| Class | Count | Verdict |
|---|---|---|
| GPU fill refused: runs not on 4 bytes | 2 textures (15 comparisons incl. synthetic levels) | **bug, fixed** (c277ade1) |
| Texels differ in any other way (format, swizzle mode, mip, array, depth, BC sizes, pitch) | 0 | none |
| GPU fill (runs) vs CPU detile | 0 differ | identical by emulation; GPU probe prepared (below) |
| First image level (base_level) vs victory-gpu `base_level` | 0 differ | none |
| vkback fills a host-written (RT/DS/UAV, non-XOR mode) texture from title memory at creation | 286 | by design: victory-gpu starts those as zeros; vkback starts them as the console would (the title's memory). Not watched or refreshed afterwards (lib.rs `watch_texture`), so GPU output is never overwritten |
| Image format: D16S8 (118) | 2 | by design: vkback D16_UNORM_S8_UINT native, D3D12 path D24S8 stand-in (pc_format) |
| Image format: A8 (65) | 2 | equivalent: R8 + (0,0,0,R) vs A8_UNORM_KHR |
| View formats on D16S8 (119/120 SRV, 56/62 UAV) | 6 | depth path (twins), not a texture fill |
| View components (A8, X8, stencil, Shader4ComponentMapping) | 0 differ | none |

## Fix details (c277ade1)

- The runs are split: word runs go to detile.comp as before. Byte runs (only the small levels, under 256 per
  texture) become vkCmdCopyBuffer regions from the umem buffer behind them (`locate_span`) into the linear
  bytes, recorded after the dispatches and before the buffer-to-image copy. Byte runs never share a word with
  a word run (tested). No shader change, so the untracked .spv files stay valid.
- `VKB_FILL_BYTE_RUNS=0` brings back the old refusal (A/B, toggles.txt). The summary line has
  `GPU fills with byte runs N (M runs)`. The two silent `false` returns of `gpu_fill_prepare` are now
  notes: "texture title memory partly outside umem (no GPU fill)" and "texture detile runs refused by the
  layout (no GPU fill)".
- Reference: victory-gpu detiles every texture on the CPU, so it never had this limit. fxceless 3461f52f
  (its GPU detile prelude) falls back to the CPU for what the card can't take. vkback can't fall back: umem
  memory is VRAM or write-combined and the CPU must not read it. The copy engine takes the bytes instead.
- record_fill_phases, record_fill_phases_now and texcheck each recorded the detile on their own. They now share
  `fill::record_detile` (rule 21).

## Open, not measured

- **CPU fill of memory outside umem ignores `hold_from`** (code reading): live.rs `provide` detiles the whole
  texture, and `upload_info` writes every level from the image's first on. Levels between that and the held
  level come from memory that may hold another texture; victory-gpu writes zeros there. rec5 has no such case,
  and in sparse mode almost all title memory is umem. Only worth fixing if a run shows CPU uploads of held
  textures.
- The 291 "texture without contents (title memory unreadable or unchanged)" in r1 may include textures that
  are partly outside umem. The new note separates those from the byte-run case.

## Verify (combined run, no own script)

- vk.log summary: `GPU fills with byte runs N (M runs)` with N > 0 in the world; `texture runs not 4-byte
  aligned` gone; "texture without contents (title memory unreadable or unchanged)" far below r1's 291. Whatever
  is left of it should show up under the two new notes.
- Screenshot pair against r1 at the same moment: surfaces that use R8/R8G8/R16 masks and normal maps with
  mips (roughness, AO, detail, decals, terrain blend masks) should no longer read as zero.
- A/B in one session, if the toggle file is in: `VKB_FILL_BYTE_RUNS=0`.
- GPU probe (seconds, through the GPU lock): `cd greenfield && cargo test --release -p vkback gpu_detile --
  --ignored`. It runs detile.comp and the byte copies against the CPU detile on 8 shapes (fill.rs
  `gpu_detile_matches_the_cpu_detile`).

## Format facts (2026-11-30)

- `frame::tiling::format` now re-exports `victory_formats::texture::format` (rule 3). The copy it
  replaced had drifted: formats 189, 190 and 191 (console-only) were in victory-formats but not
  here, so a layout victory-formats could describe was not computable by the table vkback reads
  for a texture's element bytes. A scan of 1..=191 found no other difference; test
  `tiling::format_tests::console_only_formats_have_element_sizes`. *Solid* (code and unit test; no
  run needed).
