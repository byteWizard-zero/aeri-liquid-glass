<div align="center">
  <img src="assets/icon/icon.png" alt="Aeri Liquid Glass icon" width="96">
  <h1>Aeri — Liquid Glass Edition</h1>
  <p><strong>Native Rust YouTube Music client, remastered with pure optical Apple Liquid Glass (iOS 26 / macOS Tahoe).</strong></p>
  <p>Per-pixel <code>kube.io</code> Convex Squircle Snell's law refraction · 7-band corner prism dispersion · <code>-60°</code> 5×-saturated chromatic rims · hollow <code>1.48×</code> draggable lens toggles &amp; sliders · jiggly spring physics · zero Electron.</p>

  <p>
    <a href="https://github.com/byteWizard-zero/aeri-liquid-glass/releases/latest"><img src="https://img.shields.io/badge/release-v10.0.0--stable-ff2d78?style=flat-square" alt="v10.0.0 Stable"></a>
    <img src="https://img.shields.io/badge/platform-Windows%20x64-0a84ff?style=flat-square" alt="Windows x64">
    <img src="https://img.shields.io/badge/shader-GLSL%203.30%20Snell%20Optics-8b5cf6?style=flat-square" alt="GLSL 3.30">
    <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0-30d158?style=flat-square" alt="GPL-3.0"></a>
    <a href="https://github.com/grapedjuice/aeri"><img src="https://img.shields.io/badge/upstream-grapedjuice%2Faeri-222?style=flat-square" alt="Upstream grapedjuice/aeri"></a>
  </p>

  <p>
    <a href="https://github.com/byteWizard-zero/aeri-liquid-glass/releases/latest">Download v10.0.0</a> ·
    <a href="#visual-showcase">Showcase</a> ·
    <a href="#evolution-v0--v10">v0 → v10 Journey</a> ·
    <a href="#optical-architecture">Architecture</a> ·
    <a href="#building-from-source">Build</a> ·
    <a href="docs/liquid-glass/liquid_glass_spec.md">Optics Spec</a>
  </p>
</div>

<p align="center">
  <img src="docs/liquid-glass/v10_main.png" alt="Aeri Liquid Glass v10.0.0 Home Screen" width="100%">
</p>

> **Upstream Credit**: Remastered fork of [**Aeri (`grapedjuice/aeri`)**](https://github.com/grapedjuice/aeri) by **grapedjuice** (GPL-3.0-only). All core YouTube Music streaming, audio decoding, lyrics, AirPlay/Chromecast, Aeri Link, Sing, Recap, and desktop integration belong to upstream Aeri—this edition re-architects the global visual language, GLSL refraction pipeline, floating layout shell, spring physics, and interactive controls.

---

## Visual Showcase

| Scrolled Under Curved Bezel | Active Hollow `1.48×` Toggle Lens |
| :---: | :---: |
| <img src="docs/liquid-glass/v10_scrolled.png" alt="Album art refracting and bending under the floating top and bottom capsules" width="100%"> | <img src="docs/liquid-glass/v10_toggle_hover.png" alt="Big 76x40 Apple toggle expanding into a 0-blur hollow crystal magnifying lens" width="100%"> |

| Dreamy Fluid Settings Sheet | Seamless Anti-Aliased Pills & Chips |
| :---: | :---: |
| <img src="docs/liquid-glass/v10_settings.png" alt="Inset floating 28px Settings sheet with sliding nav pill and 76x40 draggable toggles" width="100%"> | <img src="docs/liquid-glass/v9_buttons_crop.png" alt="Zero jagged lines — smooth continuous hairline rims on full-capsule mood chips" width="100%"> |

---

## What Makes This Liquid Glass (Not Glassmorphism)

| Property | Typical Glassmorphism | Aeri Liquid Glass v10.0.0 |
| :--- | :--- | :--- |
| **Optics** | Uniform `blur(20px)` milky wash | Per-pixel **`kube.io` Convex Squircle Snell's law refraction** (`y = (1-(1-x)⁴)^0.25`, `ior = 1.56`, `thickness = 52`, `bevel_slope = 2.8`) |
| **Chromatic Rim** | Flat `1px solid rgba(255,255,255,0.2)` | **`-60°` 5×-saturated chromatic specular rim** + 7-band corner/pill-end dispersion |
| **Blur Sweet Spot** | Heavy `16–30px` opaque slabs | **`0.0 px`** hollow lens droplets · **`2.8–3.8 px`** ribbed-bend chrome · **`8–9 px`** readable overlays |
| **Layout** | Docked edge-to-edge black bars | **Full-bleed scrolling viewport** underneath detached floating `26px` sidebar island, 3 top pills, and `68px` capsule dock |
| **Backdrop** | Dead gray / flat dark fill | **5-ribbon electric magenta/violet/cobalt/cyan wave aurora** handing off seamlessly to live Kawarp album art |
| **Physics** | Linear opacity fades | Underdamped **`SpringConfig::jelly()` (`420/16`)**, **`popover()` (`380/28`)**, **`fluid()` (`340/22`)**, velocity squash/stretch, & sliding mercury nav pills |
| **Toggles & Sliders** | Tiny static circles | **Big `76×40` draggable `#30D158` toggles** & **`9px` `#0A84FF` sliders**—solid white capsule at rest, **100% hollow `1.48×` magnifying glass lens** when hovered/dragged |

---

## Evolution: v0 → v10

Every iteration was built, launched, screenshotted, critically inspected, and pushed further. Read the full log in [`docs/liquid-glass/JOURNEY.md`](docs/liquid-glass/JOURNEY.md).

| v2 — Global Frost Hookup | v3 — Wireframe Borders Killed | v4 — Floating Islands & Aurora |
| :---: | :---: | :---: |
| <img src="docs/liquid-glass/v2_global_main.png" width="100%"> | <img src="docs/liquid-glass/v3_main.png" width="100%"> | <img src="docs/liquid-glass/v4_main.png" width="100%"> |

| v5 — Settings Cleared Top Pills | v7 — `kube.io` Zero-Blur Rim | v8 — Draggable Toggles & Capsules |
| :---: | :---: | :---: |
| <img src="docs/liquid-glass/v5_main.png" width="100%"> | <img src="docs/liquid-glass/v7_main.png" width="100%"> | <img src="docs/liquid-glass/v8_main.png" width="100%"> |

---

## Optical Architecture

- **`src/shader.rs`** — Native OpenGL/`glow` GLSL 3.30 pipeline capturing a padded live framebuffer (`g.sharp`, `sharp_pad = thickness * ppp * 1.35`), running exact `kube.io` Convex Squircle Snell's law displacement, 7-band corner/pill-end chromatic dispersion, `-60°` 5×-saturated directional rim lighting, adaptive luminance tinting, and a **true `0.0 px` zero-blur `frost_droplet()` fast path**.
- **`src/theme.rs`** — Shared `SpringConfig` (`snappy`, `fluid`, `jelly`, `popover`, `bouncy`), `SpringState`, `spring_rect_y()`, `spring_jelly()`, **`drag_toggle_step()`** (1:1 pointer tracking + flick commit + silky settle), seamless anti-aliased `paint_glass_capsule()`, and hollow-expanding **`paint_liquid_thumb()`**.
- **`src/preset.rs` & `assets/themes/presets/aeri.json`** — Backward-compatible `LiquidLook` schema (`#[serde(default, deny_unknown_fields)]`) and floating defaults (`player_bar: "floating"`, `sidebar: "floating"`, `bar_height: 68`, `bar_radius: 34`).
- **`src/ui/mod.rs` & `src/ui/shell.rs`** — Forced full-bleed viewport under floating islands, **5-ribbon electric wave aurora**, **sliding morphing mercury nav pill** (concentric `16px` radius), clean `Jimi Hendrix`-style minimalist floating bottom capsule, `7px` hollow-lens seek & volume sliders, and `2.8–4.5px` ribbed-bend chrome.
- **`src/ui/pages.rs`, `src/ui/nowplaying.rs`, `src/ui/mini.rs`** — Inset `28px` floating Settings sheet (zero nested glass cards!), sliding Settings nav pill, **`76×40` draggable `#30D158` toggles**, **`62×34` inline switches**, **`9px` `#0A84FF` Apple blue sliders**, and `8px` Now Playing seek scrubber.
- **`src/ui/widgets.rs`, `src/ui/palette.rs`, `src/ui/notes.rs`, `src/ui/dialogs.rs`, `src/ui/titlebar.rs`** — Smooth full-capsule mood chips, seamless single-rim pills, whisper-clean jelly icon buttons, `SpringConfig::popover()` modals & `Ctrl+K` command palette, and refined titlebar notches.

### Inspirations & References
- [**Apple — Adopting Liquid Glass**](https://developer.apple.com/documentation/technologyoverviews/adopting-liquid-glass)
- [**kube.io — Liquid Glass in the Browser: Refraction with CSS and SVG**](https://kube.io/blog/liquid-glass-css-svg/)
- [**Kyant0/AndroidLiquidGlass**](https://github.com/Kyant0/AndroidLiquidGlass)
- [**pratikone/liquid-glass-WinUI**](https://github.com/pratikone/liquid-glass-WinUI)

---

## Building from Source (Windows)

Requires **Rust** (stable, edition 2024) and **Visual Studio 2022 Build Tools** (Desktop development with C++ + Windows SDK).

```powershell
git clone https://github.com/byteWizard-zero/aeri-liquid-glass.git
cd aeri-liquid-glass
cargo test shader --locked
cargo build --release --locked
.\target\release\ytm-rs.exe
```

To test side-by-side without touching an existing Aeri install:

```powershell
$env:YTM_DATA_DIR = "$env:TEMP\aeri-liquid-glass-demo"
.\target\release\ytm-rs.exe
```

---

## License

Licensed under **GPL-3.0-only** — see [LICENSE](LICENSE). Upstream Aeri © [grapedjuice](https://github.com/grapedjuice/aeri). Liquid Glass remaster © [byteWizard-zero](https://github.com/byteWizard-zero).
