//! Real-time GLSL 3.30 Liquid Glass & Electric Aurora backdrop renderer for the
//! Aeri Liquid Glass installer. Renders directly under egui UI layers with zero
//! external textures: 5 flowing aurora ribbons, convex-squircle Snell optical rim
//! refraction, chromatic dispersion, cursor light tracking, and completion flare.

use eframe::egui_glow;
use glow::HasContext;
use std::sync::{Arc, Mutex, OnceLock};

const VERT_SRC: &str = r#"#version 330 core
out vec2 v_uv;
void main() {
    vec2 p = vec2((gl_VertexID << 1) & 2, gl_VertexID & 2);
    v_uv = p;
    gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}
"#;

const FRAG_SRC: &str = r#"#version 330 core
in vec2 v_uv;
out vec4 frag_color;

uniform vec2 u_res;
uniform float u_time;
uniform vec2 u_mouse;
uniform float u_progress;
uniform float u_mode; // 0 = idle/welcome, 1 = installing, 2 = done
uniform float u_radius;

// Rounded rectangle SDF centered at 0.
float sd_rounded(vec2 p, vec2 b, float r) {
    vec2 q = abs(p) - b + vec2(r);
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}

// Convex superellipse squircle (p=4) SDF gradient helper for bezel normals.
float bezel_profile(float d, float width) {
    float t = clamp(-d / max(width, 1.0), 0.0, 1.0);
    return pow(1.0 - pow(1.0 - t, 4.0), 0.25);
}

// Multi-ribbon electric aurora canvas (obsidian base + 5 silk ribbons + subtle bokeh).
vec3 aurora(vec2 uv, float t, vec2 mouse, float progress, float mode) {
    float aspect = u_res.x / max(u_res.y, 1.0);
    vec2 p = vec2((uv.x - 0.5) * aspect, uv.y - 0.5);
    vec2 mp = vec2((mouse.x - 0.5) * aspect, (1.0 - mouse.y) - 0.5);

    // Rich deep obsidian-indigo studio base.
    vec3 col = mix(vec3(0.016, 0.020, 0.044), vec3(0.032, 0.018, 0.058), smoothstep(-0.6, 0.7, p.x - p.y * 0.6));

    // Gentle cursor-attracted ambient bloom.
    float md = length(p - mp * 0.65);
    col += vec3(0.06, 0.16, 0.34) * exp(-md * md * 2.8) * 0.42;

    float speed = 0.55 + mode * 0.35 + (mode > 0.5 && mode < 1.5 ? 0.55 : 0.0);

    // 5 electric silk aurora ribbons — rich jewel tone without washing out crisp white text.
    vec3 c0 = vec3(0.04, 0.48, 1.00); // Apple electric blue #0A84FF
    vec3 c1 = vec3(0.37, 0.32, 0.90); // Vivid indigo #5E5CE6
    vec3 c2 = vec3(0.14, 0.76, 0.36); // Apple green #30D158
    vec3 c3 = vec3(0.92, 0.20, 0.54); // Electric rose
    vec3 c4 = vec3(0.06, 0.72, 0.88); // Deep luminous cyan

    vec3 colors[5] = vec3[5](c0, c1, c2, c3, c4);
    for (int i = 0; i < 5; i++) {
        float fi = float(i);
        float phase = fi * 1.28 + t * speed * (0.65 + fi * 0.11);
        float freq = 1.65 + fi * 0.34;
        float wave = sin(p.x * freq + phase + sin(p.x * 0.9 - phase * 0.4) * 0.65) * (0.15 + 0.035 * sin(t * 0.5 + fi));
        float offset = (fi - 2.0) * 0.095;
        float dist = abs(p.y - (wave + offset));
        float core = exp(-dist * dist * (140.0 + fi * 24.0));
        float glow = exp(-dist * dist * 16.0);
        float w_gain = (i == 2 && mode >= 1.0) ? (0.30 + 0.35 * max(progress, mode - 1.0)) : 0.22;
        col += colors[i] * (core * 0.22 + glow * w_gain * 0.42);
    }

    // Floating soft caustic orbs for depth through the glass bezel.
    vec2 o1 = vec2(-0.42 + sin(t * 0.37) * 0.14, 0.22 + cos(t * 0.41) * 0.10);
    vec2 o2 = vec2(0.40 + cos(t * 0.31) * 0.14, -0.18 + sin(t * 0.47) * 0.10);
    vec2 o3 = vec2(0.05 + sin(t * 0.29 + 1.4) * 0.22, 0.28 + cos(t * 0.33) * 0.08);
    col += vec3(0.08, 0.42, 0.88) * exp(-dot(p - o1, p - o1) * 9.0) * 0.28;
    col += vec3(0.76, 0.18, 0.54) * exp(-dot(p - o2, p - o2) * 8.5) * 0.24;
    col += vec3(0.14, 0.72, 0.44) * exp(-dot(p - o3, p - o3) * 10.5) * (0.14 + 0.16 * step(1.5, mode));

    // Completion prism flare.
    if (mode > 1.5) {
        float pulse = 0.5 + 0.5 * sin(t * 2.2);
        float d_center = length(p - vec2(0.0, 0.10));
        col += vec3(0.16, 0.76, 0.44) * exp(-d_center * d_center * 3.8) * (0.20 + 0.10 * pulse);
    }

    return col;
}

void main() {
    vec2 px = gl_FragCoord.xy;
    vec2 half_res = u_res * 0.5;
    vec2 p = px - half_res;
    float d = sd_rounded(p, half_res - vec2(1.0), u_radius);

    // Anti-aliased rounded window silhouette.
    float alpha = 1.0 - smoothstep(-1.2, 0.8, d);
    if (alpha <= 0.002) {
        discard;
    }

    vec2 uv = px / max(u_res, vec2(1.0));

    // Outward SDF normal via central differences for real optical refraction along the bezel.
    float eps = 1.5;
    vec2 grad = vec2(
        sd_rounded(p + vec2(eps, 0.0), half_res - vec2(1.0), u_radius) - sd_rounded(p - vec2(eps, 0.0), half_res - vec2(1.0), u_radius),
        sd_rounded(p + vec2(0.0, eps), half_res - vec2(1.0), u_radius) - sd_rounded(p - vec2(0.0, eps), half_res - vec2(1.0), u_radius)
    );
    vec2 n = normalize(grad + vec2(1e-5));

    float bevel_w = 44.0;
    float h = bezel_profile(d, bevel_w);
    float edge_mask = 1.0 - smoothstep(0.0, bevel_w, -d);
    float bend = edge_mask * edge_mask * 0.042;

    // 3-channel chromatic Snell dispersion near curved perimeter.
    vec2 uv_r = clamp(uv - n * bend * 1.18, 0.0, 1.0);
    vec2 uv_g = clamp(uv - n * bend * 1.00, 0.0, 1.0);
    vec2 uv_b = clamp(uv - n * bend * 0.82, 0.0, 1.0);

    vec3 bg;
    bg.r = aurora(uv_r, u_time, u_mouse, u_progress, u_mode).r;
    bg.g = aurora(uv_g, u_time, u_mouse, u_progress, u_mode).g;
    bg.b = aurora(uv_b, u_time, u_mouse, u_progress, u_mode).b;

    // Subtle vibrancy boost + dark studio glass contrast veil for razor-sharp white text.
    float lum = dot(bg, vec3(0.299, 0.587, 0.114));
    bg = mix(vec3(lum), bg, 1.42);
    bg = bg / (bg + vec3(0.45));
    bg *= 0.62;
    // Soft center vignette so hero text and toggles sit on deep velvet glass.
    float vig = length(p / max(half_res, vec2(1.0)));
    bg *= 1.0 - 0.18 * (1.0 - smoothstep(0.0, 0.95, vig));

    // Specular rim catching light from -60° top-left + subtle cursor reflection.
    vec2 light_dir = normalize(vec2(-0.5, 0.866));
    float spec_main = pow(max(dot(n, light_dir), 0.0), 3.0);
    float spec_opp = pow(max(dot(n, -light_dir), 0.0), 4.0);
    vec2 mp_dir = normalize((u_mouse - vec2(0.5, 0.5)) * vec2(1.0, -1.0) + vec2(1e-4));
    float spec_cur = pow(max(dot(n, mp_dir), 0.0), 5.0);

    float rim = exp(-pow(abs(d + 1.0) / 1.9, 2.0));
    float inner_caustic = exp(-pow(abs(d + 12.0) / 10.0, 2.0)) * (0.14 + 0.25 * h);

    vec3 rim_col = mix(vec3(0.75, 0.88, 1.0), vec3(1.0), 0.45);
    bg += rim_col * rim * (0.28 + 0.58 * spec_main + 0.26 * spec_opp + 0.28 * spec_cur);
    bg += vec3(0.52, 0.78, 1.0) * inner_caustic * (0.18 + 0.35 * spec_main);

    // Subtle top sheen gradient across upper third of glass shell.
    float sheen = smoothstep(0.62, 1.0, uv.y) * 0.065;
    bg += vec3(1.0) * sheen;

    frag_color = vec4(clamp(bg, 0.0, 1.0), alpha);
}
"#;

struct AuroraGl {
    program: glow::Program,
    vao: glow::VertexArray,
    u_res: Option<glow::UniformLocation>,
    u_time: Option<glow::UniformLocation>,
    u_mouse: Option<glow::UniformLocation>,
    u_progress: Option<glow::UniformLocation>,
    u_mode: Option<glow::UniformLocation>,
    u_radius: Option<glow::UniformLocation>,
}

static STATE: OnceLock<Mutex<Option<AuroraGl>>> = OnceLock::new();

unsafe fn compile_shader(gl: &glow::Context, ty: u32, src: &str) -> Result<glow::Shader, String> {
    unsafe {
        let s = gl.create_shader(ty)?;
        gl.shader_source(s, src);
        gl.compile_shader(s);
        if !gl.get_shader_compile_status(s) {
            let log = gl.get_shader_info_log(s);
            gl.delete_shader(s);
            return Err(log);
        }
        Ok(s)
    }
}

unsafe fn init_gl(gl: &glow::Context) -> Option<AuroraGl> {
    unsafe {
        let vs = compile_shader(gl, glow::VERTEX_SHADER, VERT_SRC).ok()?;
        let fs = compile_shader(gl, glow::FRAGMENT_SHADER, FRAG_SRC).ok()?;
        let program = gl.create_program().ok()?;
        gl.attach_shader(program, vs);
        gl.attach_shader(program, fs);
        gl.link_program(program);
        gl.delete_shader(vs);
        gl.delete_shader(fs);
        if !gl.get_program_link_status(program) {
            gl.delete_program(program);
            return None;
        }
        let vao = gl.create_vertex_array().ok()?;
        Some(AuroraGl {
            u_res: gl.get_uniform_location(program, "u_res"),
            u_time: gl.get_uniform_location(program, "u_time"),
            u_mouse: gl.get_uniform_location(program, "u_mouse"),
            u_progress: gl.get_uniform_location(program, "u_progress"),
            u_mode: gl.get_uniform_location(program, "u_mode"),
            u_radius: gl.get_uniform_location(program, "u_radius"),
            program,
            vao,
        })
    }
}

#[derive(Clone, Copy)]
pub struct BackdropParams {
    pub time: f32,
    pub mouse: [f32; 2],
    pub progress: f32,
    pub mode: f32,
    pub radius_px: f32,
}

pub fn paint_backdrop(painter: &egui::Painter, rect: egui::Rect, params: BackdropParams) {
    let cb = egui_glow::CallbackFn::new(move |info, painter| {
        let gl = painter.gl();
        let lock = STATE.get_or_init(|| Mutex::new(None));
        let mut guard = match lock.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        if guard.is_none() {
            *guard = unsafe { init_gl(gl) };
        }
        let Some(ag) = guard.as_ref() else { return };
        let [w, h] = info.screen_size_px.map(|v| v as f32);
        unsafe {
            gl.disable(glow::SCISSOR_TEST);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            gl.use_program(Some(ag.program));
            gl.uniform_2_f32(ag.u_res.as_ref(), w, h);
            gl.uniform_1_f32(ag.u_time.as_ref(), params.time);
            gl.uniform_2_f32(ag.u_mouse.as_ref(), params.mouse[0], params.mouse[1]);
            gl.uniform_1_f32(ag.u_progress.as_ref(), params.progress);
            gl.uniform_1_f32(ag.u_mode.as_ref(), params.mode);
            gl.uniform_1_f32(ag.u_radius.as_ref(), params.radius_px * info.pixels_per_point);
            gl.bind_vertex_array(Some(ag.vao));
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
        }
    });
    painter.add(egui::PaintCallback { rect, callback: Arc::new(cb) });
}
