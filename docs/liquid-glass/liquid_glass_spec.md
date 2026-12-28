# Apple Liquid Glass — Optics, Physics & Shader Spec for Aeri

**Target Repo:** `ytm-rs` (Aeri v0.5.1) — `eframe 0.37` / `egui 0.37.0`  
**Renderers:** `glow` (default OpenGL) and `wgpu 30.0.1` (opt-in Vulkan on Windows/Linux, Metal on macOS; note DX12 is not currently enabled in `Cargo.toml`)  
**Design Goal:** True Apple **Liquid Glass** (iOS 26 / macOS Tahoe / WWDC 2025) — real-time optical refraction, convex edge lensing, chromatic dispersion, Fresnel specular rim lighting, content-aware adaptive tinting, metaball-like `GlassEffectContainer` SDF merging, and gel-like spring-mass physics. Explicitly **not** a flat frosted backdrop blur.

---

## 1. Architectural Overview: Why Frosted Blur Fails & What Makes It "Liquid"

A traditional frosted blur (`backdrop-filter: blur(N)`) uniformly scatters pixels inside a clipped box. Apple's Liquid Glass instead treats UI chrome as a **physical, plano-convex refractive lens** floating above live content:

| Property | Frosted Blur (Old) | Apple Liquid Glass (Target) |
|---|---|---|
| **Geometry** | Hard-edged or circular rounded rect | Continuous-curvature squircle / capsule SDF (`smin` mergeable) |
| **Interior Optics** | Uniform Gaussian/box blur | Near-clear center with **Snell's law refraction** along curved bezel |
| **Edge Lensing** | None | **Convex bezel magnification** compresses/bends content inward at rim |
| **Dispersion** | None | Subtle **RGB wavelength split** strictly weighted to steep bevel normals |
| **Lighting** | Static 1px white border | **Schlick Fresnel + directional specular glint + pointer-reactive highlight** |
| **Color / Legibility** | Fixed alpha tint | **Adaptive luminance modulation** (Clear vs. Tinted modes) + saturation boost |
| **Grouping** | Overlapping stacked blurs | **`GlassEffectContainer`**: single optical pass over polynomial-`smin` merged SDF |
| **Motion** | Linear fade / scale | **Critically/under-damped spring-mass physics**, velocity stretch/squash, ripple |

### Dual-Backend Strategy for Aeri
Because Aeri ships with **`glow` (OpenGL)** as default and **`wgpu` (Vulkan/Metal)** as opt-in:
1. **Primary Pipeline (`wgpu` / WGSL):** Full 3-pass pipeline — (a) downsampled **Dual Kawase blur** mip chain, (b) **Unified Glass Optical Pass** (`GlassEffectContainer` SDF + Snell refraction + dispersion + Fresnel + adaptive tint), (c) crisp egui vector/glyph overlay pass.
2. **Parity Fallback (`glow` / GLSL 330):** Identical math ported 1:1 from WGSL (only `textureSample` → `texture` and `vec4<f32>` → `vec4`), injected via `eframe::egui_glow::CallbackFn`.
3. **Graceful Degradation (Accessibility / Low-power GPU):** Automatically drops dispersion & refraction when `Reduce Transparency` is active, falls back to tinted high-contrast translucent surface.

---

## 2. Geometry: Continuous-Curvature SDF & `GlassEffectContainer` Merging

### 2.1 Analytical Rounded-Rect / Capsule SDF (with Squircle Bias)
Standard circular corners (`r`) have a $C^1$ curvature jump where straight edges meet the arc. Apple uses continuous corners (superellipse-like). For real-time 120fps SDF evaluation without expensive iterative root-finding, use Inigo Quilez's exact rounded box with optional **p-norm squircle corner shaping** ($p \in [2.0, 4.0]$; $p = 2.0$ is circular, $p \approx 3.2$ closely approximates Apple's continuous corner):

```wgsl
// p: point relative to box center (px)
// b: half-extents of box (px)
// r: corner radius (px), clamped to min(b.x, b.y)
// smoothness: 2.0 = circular arc, 3.2 = Apple-like continuous squircle
fn sd_squircle_box(p: vec2<f32>, b: vec2<f32>, r: f32, smoothness: f32) -> f32 {
    let q = abs(p) - b + vec2<f32>(r);
    let outside = max(q, vec2<f32>(0.0));
    let outside_dist = pow(
        pow(outside.x, smoothness) + pow(outside.y, smoothness),
        1.0 / smoothness
    );
    return outside_dist + min(max(q.x, q.y), 0.0) - r;
}
```
> **Capsule / Pill shortcut:** Setting `r = min(b.x, b.y)` with `smoothness = 2.0` yields an exact capsule for the scrubber thumb, volume pill, and floating icon pills.

### 2.2 `GlassEffectContainer`: Polynomial Smooth Union (`smin`)
To replicate SwiftUI's `GlassEffectContainer` (where adjacent glass buttons/pills melt together like mercury droplets and share **one unified optical buffer**):

```wgsl
// Polynomial cubic smooth minimum (Inigo Quilez)
// k: blend radius in logical pixels (typically 12.0 - 24.0 px)
fn smin_cubic(a: f32, b: f32, k: f32) -> f32 {
    if k <= 0.0001 {
        return min(a, b);
    }
    let h = max(k - abs(a - b), 0.0) / k;
    return min(a, b) - h * h * h * k * (1.0 / 6.0);
}
```
- **Why one unified pass?** Rendering overlapping glass widgets individually causes double-refraction artifacts and doubles GPU fill-rate. Instead, pack up to 16 active `GlassShape` primitives inside a container uniform buffer, fold them with `smin_cubic` into a single distance `d`, and compute the surface normal **once** on the merged boundary.
- **Anti-aliasing:** Compute pixel coverage with `fwidth` or fixed 1px screen-space feather:
  ```wgsl
  let aa = max(fwidth(d), 1.0);
  let alpha = smoothstep(aa * 0.5, -aa * 0.5, d);
  ```

---

## 3. Optical Lensing, Bezel Thickness & Snell's Law Refraction

### 3.1 Plano-Convex Lens Height Profile $h(d)$
Inside the glass (`d < 0`), define a normalized bezel distance $u \in [0, 1]$ across a bezel width $w$ (in logical px):
$$u = \text{clamp}\left(\frac{-d}{w},\ 0,\ 1\right)$$

Apple's Liquid Glass bezel behaves like a **rounded squircle meniscus** rather than a linear chamfer. Use a quarter-circle / superellipse height profile:
$$h(u) = \sqrt{1 - (1 - u)^2} \quad \text{(circular meniscus)}$$
Or for a crisper, flatter central optical plateau (more legible behind song titles):
$$h(u) = \left(1 - (1 - u)^{k_b}\right)^{1/k_b}, \quad k_b \in [2.2, 4.0]$$

Its analytical slope magnitude (derivative w.r.t. bezel distance) is steepest at the outer rim ($u \to 0$) and cleanly flattens to $0$ at the plateau ($u \to 1$):
$$\frac{dh}{du} = \frac{(1 - u)^{k_b - 1}}{\left(1 - (1 - u)^{k_b}\right)^{1 - 1/k_b}}$$

### 3.2 3D Surface Normal Reconstruction
Compute the 2D outward SDF gradient $\mathbf{g} = \nabla d$ via central differences (or exact analytical derivative if single shape; finite difference `eps = 1.0` works seamlessly across `smin`-merged containers):
$$\mathbf{n} = \text{normalize}\Big(\big(-\mathbf{g} \cdot \text{clamp}(\tfrac{dh}{du} \cdot s_n,\ 0,\ 2.5),\ 1.0\big)\Big)$$
Where $s_n$ (`bevel_slope`) controls lens curvature intensity. Notice:
- In the flat interior ($u = 1$), $\mathbf{n} = (0, 0, 1)$ → zero distortion, crisp readability.
- Near the curved rim ($u \to 0$), $\mathbf{n}$ tilts outward sharply → strong edge lensing and rim highlights.

### 3.3 Snell's Law Refraction & Edge Magnification
Cast a virtual orthographic view ray straight down along $\mathbf{I} = (0, 0, -1)$ into a glass medium with Index of Refraction $\eta_g$ (physical crown glass: `1.52`; subtle UI sweet spot: `1.18 – 1.45` depending on component thickness).

Using WGSL's built-in `refract(I, N, eta)` with $\eta = \eta_{\text{air}} / \eta_g = 1.0 / \eta_g$:
$$\mathbf{R} = \text{refract}(\mathbf{I}, \mathbf{n}, 1.0 / \eta_g)$$
The screen-space UV displacement scales with effective glass thickness $T \cdot h(u)$:
$$\Delta \text{uv} = \mathbf{R}_{xy} \cdot \frac{T_{\text{px}}}{\text{resolution}} \cdot \text{lensing\_strength}$$

> **Convex Edge Magnification Trick:** Adding a subtle outward bias proportional to `(1.0 - u)^2 * mag_px` compresses the perimeter background slightly inward, reproducing the unmistakable "thick glass edge wraps the album art around the corner" optical cue of macOS Tahoe / iOS 26.

---

## 4. Chromatic Dispersion (RGB Channel Splitting)

Physical glass exhibits higher refractive index at shorter wavelengths (Cauchy's equation: $\eta_B > \eta_G > \eta_R$). Keep dispersion **whisper-subtle** and **masked strictly to the curved bezel** (`edge_mask = (1.0 - u)^2`) so text and interior album art never look blurry or "glitchy":

```wgsl
let disp = u_glass.dispersion * edge_mask; // Typical u_glass.dispersion: 0.015 - 0.06
let ior_r = u_glass.ior * (1.0 - disp * 0.5);
let ior_g = u_glass.ior;
let ior_b = u_glass.ior * (1.0 + disp * 0.5);

let refr_r = refract(incident, normal, 1.0 / ior_r);
let refr_g = refract(incident, normal, 1.0 / ior_g);
let refr_b = refract(incident, normal, 1.0 / ior_b);

let scale = (u_glass.thickness_px * thickness_factor) / u_frame.resolution;
let uv_r = clamp(uv + refr_r.xy * scale, vec2(0.001), vec2(0.999));
let uv_g = clamp(uv + refr_g.xy * scale, vec2(0.001), vec2(0.999));
let uv_b = clamp(uv + refr_b.xy * scale, vec2(0.001), vec2(0.999));

let bg_r = sample_glass_backdrop(uv_r, blur_lod).r;
let bg_g = sample_glass_backdrop(uv_g, blur_lod).g;
let bg_b = sample_glass_backdrop(uv_b, blur_lod).b;
let refracted = vec3<f32>(bg_r, bg_g, bg_b);
```

- **Velocity boost:** During fast drags (scrubber scrubbing, window resize, sidebar collapse), transiently multiply `dispersion` by `1.0 + clamp(speed * 0.0015, 0.0, 0.8)` for tactile liquid sparkle.

---

## 5. Fresnel, Directional Specular & Pointer-Reactive Glint

Real Liquid Glass has **three layered reflections**:

1. **Schlick Fresnel Rim** (grazing-angle energy conservation):
   $$F(\theta) = F_0 + (1 - F_0)(1 - \max(\mathbf{n} \cdot \mathbf{V}, 0))^5, \quad F_0 = 0.04 \text{ (glass)}$$
   Produces a continuous hairline luminous rim tracing every curve of the squircle/capsule.

2. **Virtual Key Light + Opposite Counter-Bevel** (Blinn-Phong / GGX approximation):
   - Primary directional light anchored top-left: $\mathbf{L}_1 = \text{normalize}(-0.55, -0.75, 0.37)$.
   - Soft cool bounce/rim light from bottom-right: $\mathbf{L}_2 = \text{normalize}(0.50, 0.72, 0.48)$.
   - Half-vector $\mathbf{H}_i = \text{normalize}(\mathbf{L}_i + \mathbf{V})$.
   - Tight top edge highlight + softer bottom inner bevel reflection:
     ```wgsl
     let spec_primary = pow(max(dot(normal, h1), 0.0), 48.0) * 0.65;
     let spec_sheen   = pow(max(dot(normal, h1), 0.0), 10.0) * 0.14;
     let spec_bottom  = pow(max(dot(normal, h2), 0.0), 28.0) * 0.25;
     ```

3. **Pointer-Reactive Glint** (desktop substitute for iOS gyroscope tilt):
   - Convert mouse position relative to the glass widget into a subtle local light angle:
     ```wgsl
     let ptr_vec = u_frame.pointer_px - frag_pos;
     let ptr_dist = length(ptr_vec);
     let ptr_falloff = exp(-ptr_dist * ptr_dist / (2.0 * 140.0 * 140.0));
     let l_ptr = normalize(vec3<f32>(ptr_vec / max(ptr_dist, 1.0) * 0.65, 0.76));
     let h_ptr = normalize(l_ptr + view_dir);
     let spec_ptr = pow(max(dot(normal, h_ptr), 0.0), 24.0) * ptr_falloff * u_glass.hover_amount * 0.45;
     ```
   - Adds an unmistakable glassy sheen that glides along the edge of the player bar, buttons, and pills as you sweep the cursor across them.

4. **Inner Micro-Bevel Stroke (1–1.5px):**
   ```wgsl
   let inner_rim = smoothstep(-2.0, -0.25, d) * smoothstep(0.5, -0.25, d);
   let rim_light = mix(0.18, 0.72, clamp(-normal.y * 0.5 + 0.5, 0.0, 1.0));
   ```
   Top rim shines bright; bottom rim stays subtler — gives crisp figure-ground separation even over identical-luminance album art.

---

## 6. Content-Aware Adaptive Tinting & Legibility Modulation

Album art swings violently from pure black (`#050505`) to neon pink or pure white. Fixed glass alpha fails contrast checks.

### 6.1 Dual-Sample Luminance Probe
Sample the **deepest Dual Kawase mip** (tiny, already blurred average color over the panel footprint) once per fragment or once per frame on CPU:
$$Y_{\text{bg}} = \text{dot}(\mathbf{c}_{\text{avg}},\ \langle 0.2126, 0.7152, 0.0722 \rangle)$$

### 6.2 Adaptive Vibrancy & Tint Formula
1. **Saturation Boost (vibrancy):** Physical glass subtly enriches the color of light passing through it:
   ```wgsl
   fn boost_saturation(c: vec3<f32>, factor: f32) -> vec3<f32> {
       let lum = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
       return max(mix(vec3<f32>(lum), c, factor), vec3<f32>(0.0));
   }
   // Typical factor: 1.25 - 1.45 (Clear mode), 1.10 (Tinted mode)
   ```
2. **Adaptive Tint & Opacity Shift:**
   - **Dark album art ($Y_{\text{bg}} < 0.35$):** Lift glass tint slightly with cool translucent white (`vec3(0.95, 0.97, 1.0)`) at low alpha (`0.06–0.12`), keep text crisp light (`#FFFFFF` at 92%–100%).
   - **Mid-tone / vivid art ($0.35 \le Y_{\text{bg}} \le 0.65$):** Increase dark-scrim tint slightly (`alpha 0.22–0.36` in dark theme, or light-scrim in light theme) so WCAG AA ($\ge 4.5:1$) is preserved for track title/artist/lyrics.
   - **Bright album art ($Y_{\text{bg}} > 0.65$):** Either (a) switch to **darkened smoked glass** (`vec3(0.06, 0.07, 0.09)` at `alpha 0.42–0.58`) when UI theme is Dark, or (b) switch to frosted white (`alpha 0.55–0.70`) with dark ink (`#111113`) when UI theme is Light.
3. **Clear vs. Tinted User Setting (Apple iOS/macOS 26.1 parity):**
   - **Clear mode:** High refraction, low tint alpha (`0.06–0.18`), strong rim specular.
   - **Tinted mode:** Higher base opacity (`0.38–0.60`), slightly softer dispersion, maximum contrast.

---

## 7. Backdrop Blur Pipeline: Dual Kawase Mip Chain

Never run a wide Gaussian kernel inside the refraction shader. Use a **Dual Kawase Blur** (ARM / Marius Bjorge) — 4–5 passes total, tiny bandwidth, silky Gaussian-like falloff:

1. **Downsample pass (`1/2 → 1/4 → 1/8 → 1/16`):** 5 bilinear taps (center weight 4, 4 diagonal corners at $\pm (0.5 + \text{offset}) \cdot \text{texel}$ weight 1 each, divide by 8).
2. **Upsample pass (back to `1/2` res):** 8 bilinear taps (tent filter around pixel, divide by 12).
3. Feed **two textures** (or a mipmapped texture) into the glass shader:
   - `tex_sharp`: full-res backdrop (sampled near the clear optical center or for crisp micro-refractions).
   - `tex_blurred`: Dual Kawase `1/2` or `1/4` res result (sampled when `blur_amount > 0`).
   - Blend via `mix(sharp, blurred, u_glass.frost)` — gives you continuous control from pure crystal lens (`frost = 0.0`) to silky frosted prism (`frost = 0.75`).

---

## 8. Fluid Spring-Mass Physics & Gel-Like Deformation

Glass in iOS 26 / macOS Tahoe doesn't snap with `ease-out` cubic Béziers; it behaves like a viscous droplet with **mass, stiffness, and damping**.

### 8.1 Analytical / Semi-Implicit Damped Harmonic Oscillator (Rust)
Use sub-stepped semi-implicit Euler (or exact analytical solution) so physics stays stable across 60Hz, 120Hz, 144Hz, and VSync hitches:

```rust
#[derive(Clone, Copy, Debug)]
pub struct Spring {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
    pub stiffness: f32, // ω² (angular frequency squared)
    pub damping: f32,   // 2 * ζ * ω
}

impl Spring {
    /// ζ = 1.0 is critically damped; 0.68..0.82 gives tactile Apple gel bounce.
    pub fn from_response_damping(response_sec: f32, damping_ratio: f32, initial: f32) -> Self {
        let omega = core::f32::consts::TAU / response_sec.max(0.05);
        Self {
            value: initial,
            velocity: 0.0,
            target: initial,
            stiffness: omega * omega,
            damping: 2.0 * damping_ratio * omega,
        }
    }

    pub fn step(&mut self, dt: f32) -> f32 {
        let clamped_dt = dt.clamp(0.0, 0.05);
        let substeps = ((clamped_dt / 0.004).ceil() as usize).clamp(1, 8);
        let h = clamped_dt / substeps as f32;
        for _ in 0..substeps {
            let force = (self.target - self.value) * self.stiffness - self.velocity * self.damping;
            self.velocity += force * h;
            self.value += self.velocity * h;
        }
        self.value
    }

    pub fn is_settled(&self) -> bool {
        (self.target - self.value).abs() < 0.001 && self.velocity.abs() < 0.01
    }
}
```

### 8.2 Recommended Spring Presets
| Interaction | `response_sec` | `damping_ratio` ($\zeta$) | Visual Feel |
|---|---|---|---|
| **Hover lift / specular fade** | `0.28` | `0.85` | Silky, prompt, zero wobble |
| **Button press / bounce** | `0.24` | `0.62` | Crisp tactile gel rebound |
| **Scrubber thumb drag & release** | `0.32` | `0.70` | Fluid droplet stretch & snap |
| **Volume pill expand / collapse** | `0.38` | `0.74` | Liquid mercury `smin` merge |
| **Floating card / Lyrics sheet** | `0.46` | `0.82` | Weighted glass momentum |
| **Album art palette transition** | `0.75` | `1.00` | Critically damped ambient crossfade |

### 8.3 Velocity-Based Stretch & Squash (Area-Preserving)
When a pill, scrubber thumb, or floating tab indicator translates with velocity $\mathbf{v}$ (px/s):
- Elongate along motion axis and compress orthogonally to preserve visual volume:
  ```rust
  let speed = velocity.length();
  let stretch = (1.0 + (speed * 0.00045).min(0.22));
  let squash = 1.0 / stretch.sqrt(); // preserves 2D area
  ```
- Feed `(scale_x, scale_y)` directly into the SDF half-extents `b` for zero-blur vector deformation.

### 8.4 Pointer-Press Ripple
On `pointer_down` inside a glass widget, emit a transient radial wave centered at click point $\mathbf{p}_0$ with age $t \in [0, 0.55]$ s:
$$\text{ripple}(p, t) = \sin\Big((|\mathbf{p} - \mathbf{p}_0| - v_r t) \cdot \omega_r\Big) \cdot e^{-|\mathbf{p} - \mathbf{p}_0|/d_r} \cdot (1 - t/0.55)^2$$
Perturb the glass normal slightly by $\nabla \text{ripple}$ (`amplitude ≈ 0.12`). Costs 6 ALU ops and makes every button feel physically alive under the cursor.

---

## 9. Complete WGSL Fragment Shader Core (Ready for `wgpu 30`)

```wgsl
struct FrameUniforms {
    resolution: vec2<f32>,
    pointer_px: vec2<f32>,
    time: f32,
    reduce_transparency: f32, // 0.0 or 1.0
    reduce_motion: f32,       // 0.0 or 1.0
    theme_is_light: f32,      // 0.0 = dark, 1.0 = light
};

struct GlassShape {
    center_px: vec2<f32>,
    half_size_px: vec2<f32>,
    corner_radius: f32,
    smoothness: f32,      // 2.0 = circle/capsule, 3.2 = squircle
    _pad: vec2<f32>,
};

struct GlassContainerUniforms {
    shape_count: u32,
    smin_k: f32,          // 0.0 = independent, 12..24.0 = mercury merge
    ior: f32,             // 1.18 - 1.52
    thickness_px: f32,    // 12.0 - 44.0
    bevel_width_px: f32,  // 10.0 - 36.0
    bevel_curve: f32,     // 2.2 - 4.0 (higher = flatter interior plateau)
    bevel_slope: f32,     // 0.6 - 1.8
    dispersion: f32,      // 0.0 - 0.08
    frost: f32,           // 0.0 - 1.0 (mix sharp vs Dual Kawase blur)
    saturation: f32,      // 1.15 - 1.45
    tint_alpha: f32,      // base tint opacity (Clear ~0.10, Tinted ~0.48)
    hover_amount: f32,    // spring-smoothed [0, 1]
    ripple_pos: vec2<f32>,
    ripple_age: f32,      // seconds since press; >= 1.0 disables
    ripple_strength: f32,
    tint_color: vec4<f32>,
    shapes: array<GlassShape, 16>,
};

@group(0) @binding(0) var<uniform> u_frame: FrameUniforms;
@group(0) @binding(1) var<uniform> u_glass: GlassContainerUniforms;
@group(0) @binding(2) var tex_sharp: texture_2d<f32>;
@group(0) @binding(3) var tex_blurred: texture_2d<f32>;
@group(0) @binding(4) var tex_sampler: sampler;

fn sd_squircle_box(p: vec2<f32>, b: vec2<f32>, r: f32, s: f32) -> f32 {
    let rad = min(r, min(b.x, b.y));
    let q = abs(p) - b + vec2<f32>(rad);
    let o = max(q, vec2<f32>(0.0));
    let out_d = pow(pow(o.x, s) + pow(o.y, s), 1.0 / s);
    return out_d + min(max(q.x, q.y), 0.0) - rad;
}

fn smin_cubic(a: f32, b: f32, k: f32) -> f32 {
    if k <= 0.001 { return min(a, b); }
    let h = max(k - abs(a - b), 0.0) / k;
    return min(a, b) - h * h * h * k * (1.0 / 6.0);
}

fn eval_container_sdf(pos: vec2<f32>) -> f32 {
    var d = 1e6;
    let count = min(u_glass.shape_count, 16u);
    for (var i = 0u; i < count; i = i + 1u) {
        let s = u_glass.shapes[i];
        let di = sd_squircle_box(pos - s.center_px, s.half_size_px, s.corner_radius, s.smoothness);
        d = select(smin_cubic(d, di, u_glass.smin_k), di, i == 0u);
    }
    return d;
}

fn boost_saturation(c: vec3<f32>, factor: f32) -> vec3<f32> {
    let lum = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
    return max(mix(vec3<f32>(lum), c, factor), vec3<f32>(0.0));
}

fn sample_backdrop(uv: vec2<f32>) -> vec3<f32> {
    let c_uv = clamp(uv, vec2<f32>(0.001), vec2<f32>(0.999));
    let sharp = textureSampleLevel(tex_sharp, tex_sampler, c_uv, 0.0).rgb;
    let blur = textureSampleLevel(tex_blurred, tex_sampler, c_uv, 0.0).rgb;
    return mix(sharp, blur, u_glass.frost);
}

@fragment
fn fs_liquid_glass(@builtin(position) frag_coord: vec4<f32>) -> @location(0) vec4<f32> {
    let pos = frag_coord.xy;
    let uv = pos / u_frame.resolution;
    let d = eval_container_sdf(pos);

    let aa = max(fwidth(d), 1.0);
    let alpha = smoothstep(aa * 0.5, -aa * 0.5, d);
    if alpha <= 0.001 {
        discard;
    }

    // Accessibility fast path: Reduce Transparency
    if u_frame.reduce_transparency > 0.5 {
        let base = mix(vec3<f32>(0.11, 0.11, 0.13), vec3<f32>(0.94, 0.94, 0.96), u_frame.theme_is_light);
        return vec4<f32>(base, alpha * 0.94);
    }

    // Normalized bezel distance u: 0 at outer rim, 1 inside flat plateau
    let u = clamp(-d / max(u_glass.bevel_width_px, 1.0), 0.0, 1.0);
    let one_m_u = 1.0 - u;
    let k = u_glass.bevel_curve;
    let inner_term = max(1.0 - pow(one_m_u, k), 1e-4);
    let height = pow(inner_term, 1.0 / k);
    let slope = pow(one_m_u, max(k - 1.0, 0.01)) / pow(inner_term, 1.0 - 1.0 / k);
    let edge_mask = one_m_u * one_m_u;

    // 2D SDF gradient via central differences (works across smin-merged containers)
    let eps = 1.0;
    let grad = vec2<f32>(
        eval_container_sdf(pos + vec2<f32>(eps, 0.0)) - eval_container_sdf(pos - vec2<f32>(eps, 0.0)),
        eval_container_sdf(pos + vec2<f32>(0.0, eps)) - eval_container_sdf(pos - vec2<f32>(0.0, eps))
    ) / (2.0 * eps);

    // Optional press ripple normal perturbation
    var ripple_n = vec2<f32>(0.0);
    if u_frame.reduce_motion < 0.5 && u_glass.ripple_age < 0.65 && u_glass.ripple_strength > 0.001 {
        let rp = pos - u_glass.ripple_pos;
        let rd = max(length(rp), 1.0);
        let life = 1.0 - u_glass.ripple_age / 0.65;
        let wave = cos((rd - u_glass.ripple_age * 420.0) * 0.085)
                 * exp(-rd / 110.0) * life * life * u_glass.ripple_strength;
        ripple_n = (rp / rd) * wave * 0.14;
    }

    let n_xy = -grad * clamp(slope * u_glass.bevel_slope, 0.0, 2.5) + ripple_n;
    let normal = normalize(vec3<f32>(n_xy, 1.0));
    let incident = vec3<f32>(0.0, 0.0, -1.0);
    let view_dir = vec3<f32>(0.0, 0.0, 1.0);

    // Snell refraction + bezel-masked chromatic dispersion
    let disp = u_glass.dispersion * edge_mask;
    let r_vec = refract(incident, normal, 1.0 / (u_glass.ior * (1.0 - disp * 0.5)));
    let g_vec = refract(incident, normal, 1.0 / u_glass.ior);
    let b_vec = refract(incident, normal, 1.0 / (u_glass.ior * (1.0 + disp * 0.5)));
    let uv_scale = (u_glass.thickness_px * height) / u_frame.resolution;

    let bg_r = sample_backdrop(uv + r_vec.xy * uv_scale).r;
    let bg_g = sample_backdrop(uv + g_vec.xy * uv_scale).g;
    let bg_b = sample_backdrop(uv + b_vec.xy * uv_scale).b;
    var color = boost_saturation(vec3<f32>(bg_r, bg_g, bg_b), u_glass.saturation);

    // Content-aware adaptive tinting
    let bg_lum = dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
    let adaptive_scrim = select(
        mix(u_glass.tint_alpha, min(u_glass.tint_alpha + 0.28, 0.62), smoothstep(0.42, 0.82, bg_lum)),
        mix(u_glass.tint_alpha, min(u_glass.tint_alpha + 0.22, 0.68), smoothstep(0.55, 0.15, bg_lum)),
        u_frame.theme_is_light > 0.5
    );
    color = mix(color, u_glass.tint_color.rgb, adaptive_scrim);

    // Fresnel + Directional Specular + Pointer-Reactive Glint
    let ndotv = max(dot(normal, view_dir), 0.0);
    let fresnel = 0.04 + 0.96 * pow(1.0 - ndotv, 5.0);

    let l1 = normalize(vec3<f32>(-0.55, -0.75, 0.37));
    let l2 = normalize(vec3<f32>(0.50, 0.72, 0.48));
    let h1 = normalize(l1 + view_dir);
    let h2 = normalize(l2 + view_dir);

    let spec = pow(max(dot(normal, h1), 0.0), 48.0) * 0.60
             + pow(max(dot(normal, h1), 0.0), 10.0) * 0.12
             + pow(max(dot(normal, h2), 0.0), 28.0) * 0.22;

    var ptr_spec = 0.0;
    if u_glass.hover_amount > 0.005 {
        let pv = u_frame.pointer_px - pos;
        let pd = max(length(pv), 1.0);
        let pfall = exp(-pd * pd / (2.0 * 140.0 * 140.0));
        let lp = normalize(vec3<f32>((pv / pd) * 0.65, 0.76));
        let hp = normalize(lp + view_dir);
        ptr_spec = pow(max(dot(normal, hp), 0.0), 24.0) * pfall * u_glass.hover_amount * 0.42;
    }

    // Crisp 1.25px inner bevel rim
    let inner_rim = smoothstep(-2.0, -0.25, d) * smoothstep(0.6, -0.25, d);
    let rim_bias = mix(0.16, 0.70, clamp(-normal.y * 0.5 + 0.5, 0.0, 1.0));
    let highlight = fresnel * 0.42 + spec + ptr_spec + inner_rim * rim_bias * 0.55;

    let final_rgb = color + vec3<f32>(highlight);
    return vec4<f32>(final_rgb, alpha);
}
```

---

## 10. Component Parameter Table for Aeri

| Aeri Component | Radius (px) | `smoothness` | `smin_k` | `ior` | `thickness_px` | `bevel_width_px` | `dispersion` | `frost` | `tint_alpha` (Clear / Tinted) |
|---|---|---|---|---|---|---|---|---|---|
| **Now Playing Player Bar** | 28 | 3.0 | 0 | 1.32 | 32 | 26 | 0.035 | 0.48 | 0.14 / 0.46 |
| **Left Sidebar Panel** | 20 | 3.2 | 0 | 1.20 | 22 | 22 | 0.015 | 0.65 | 0.18 / 0.52 |
| **Floating Album / Lyrics Card** | 24 | 3.2 | 0 | 1.26 | 28 | 24 | 0.025 | 0.55 | 0.14 / 0.48 |
| **Transport Buttons (Container)** | capsule | 2.0 | 14 | 1.42 | 26 | 14 | 0.045 | 0.25 | 0.08 / 0.36 |
| **Scrubber Thumb (Droplet)** | capsule | 2.0 | 10 | 1.48 | 28 | 12 | 0.055 | 0.10 | 0.04 / 0.20 |
| **Volume Pill (Container)** | capsule | 2.0 | 12 | 1.38 | 22 | 14 | 0.040 | 0.28 | 0.09 / 0.38 |
| **Toast / Context Menu** | 16 | 3.2 | 0 | 1.30 | 24 | 18 | 0.030 | 0.58 | 0.16 / 0.50 |

---

## 11. Windows / DWM + Performance Budget (60–120 fps)

### Frame Budget Breakdown (1440p, integrated GPU baseline — 8.3 ms for 120 fps)
| Pass | Resolution | Est. Cost (iGPU) | Est. Cost (dGPU) |
|---|---|---|---|
| Scene / Album Art Backdrop | 100% | 0.6 ms | 0.15 ms |
| Dual Kawase Downsample (4 lvls) | 50%→6.25% | 0.45 ms | 0.08 ms |
| Dual Kawase Upsample (3 lvls) | 12.5%→50% | 0.35 ms | 0.06 ms |
| Unified Glass Container Pass | Over glass AABBs only | 0.7–1.2 ms | 0.15 ms |
| egui Text / Icon Overlay | 100% | 0.8 ms | 0.25 ms |
| **Total GPU Frame** | — | **~2.9–3.4 ms** | **~0.7 ms** |

### Critical Optimization & Windows Rules
1. **Tight Scissor / Quad Bounds:** Never run `eval_container_sdf` across the full window. Draw one screen-aligned quad expanded by `bevel_width_px + aa` around each `GlassEffectContainer`'s union AABB.
2. **Cache Backdrop Blur When Static:** In a music player, the album art backdrop is static 95% of the time between track changes and scrolling. Skip the Dual Kawase chain when neither scroll offset, track artwork, nor window size changed — cuts idle GPU usage to near 0%.
3. **Avoid Windows DWM Double-Blur:** On Windows 11, do **not** stack `DWMWA_SYSTEMBACKDROP_TYPE` (Mica/Acrylic) directly behind opaque glass panels unless Aeri's window itself is meant to be translucent against the desktop; use DWM only for the outer window shadow/rounded corners (`DWMWCP_ROUND`), and let Aeri's own shader refract the album-art canvas.
4. **Sleep When Springs Settle:** Only call `ctx.request_repaint()` while any `Spring::is_settled()` is `false`, a ripple is active, or the pointer is hovering over an interactive glass container.
5. **Accessibility Flags to Wire:**
   - **Windows `Reduce Transparency`:** Query `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\EnableTransparency == 0` (via `windows` crate already in `Cargo.toml`).
   - **Windows `Reduce Motion`:** Query `SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION)`.
   - **In-app Settings:** Expose `Glass Style: Clear / Tinted / Off` (mirrors iOS/macOS 26.1's Clear vs. Tinted toggle) and a subtle `Refraction Intensity` slider.
