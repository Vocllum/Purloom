// Purloom Studio GPU 2D Renderer Shaders (WGSL / wgpu 26)
// All color inputs are straight-alpha sRGB [0..1]; pipeline targets are premultiplied Rgba8Unorm.

struct ViewportUniform {
    size: vec2<f32>,
    inv_size: vec2<f32>,
    flags: vec4<f32>, // x: srgb_to_linear_on_present (0 or 1), y: backdrop_time_override (0 or 1), z: backdrop_time_sec, w: reserved
}

@group(0) @binding(0)
var<uniform> u_viewport: ViewportUniform;

// ---- Math helpers ----

fn sd_rounded_box(p: vec2<f32>, half_size: vec2<f32>, radii: vec4<f32>) -> f32 {
    // radii = (tl, tr, br, bl)
    let r_right = select(radii.z, radii.y, p.y < 0.0);
    let r_left = select(radii.w, radii.x, p.y < 0.0);
    let r = min(select(r_left, r_right, p.x > 0.0), min(half_size.x, half_size.y));
    let q = abs(p) - half_size + vec2<f32>(r, r);
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0))) - r;
}

fn eval_clip_alpha(frag_pos: vec2<f32>, clip_rect: vec4<f32>, clip_radius: f32) -> f32 {
    if (clip_rect.z <= 0.0 || clip_rect.w <= 0.0) {
        return 1.0;
    }
    let half_size = clip_rect.zw * 0.5;
    let center = clip_rect.xy + half_size;
    let d = sd_rounded_box(frag_pos - center, half_size, vec4<f32>(clip_radius));
    return clamp(0.5 - d, 0.0, 1.0);
}

// Fast smooth erf approximation (max error < 5e-4), used for analytic Gaussian rounded-rect shadows.
fn erf_approx(x: vec2<f32>) -> vec2<f32> {
    let s = sign(x);
    let a = abs(x);
    let t = 1.0 + (0.278393 + (0.230389 + 0.078108 * (a * a)) * a) * a;
    let t2 = t * t;
    return s - s / (t2 * t2);
}

fn shadow_x_integral(x: f32, y: f32, sigma: f32, corner: f32, half_size: vec2<f32>) -> f32 {
    let delta = min(half_size.y - corner - abs(y), 0.0);
    let curved = half_size.x - corner + sqrt(max(0.0, corner * corner - delta * delta));
    let inv = 0.70710678 / max(sigma, 0.001);
    let integral = 0.5 + 0.5 * erf_approx(vec2<f32>(x + curved, x - curved) * inv);
    return integral.x - integral.y;
}

// Separable 2D Gaussian convolution of a rounded rectangle (Evan Wallace / GPUI analytic shadow).
fn rounded_box_shadow_alpha(
    p: vec2<f32>,
    half_size: vec2<f32>,
    radius: f32,
    sigma: f32,
) -> f32 {
    if (sigma < 0.35) {
        let d = sd_rounded_box(p, half_size, vec4<f32>(radius));
        return clamp(0.5 - d, 0.0, 1.0);
    }
    let d_box = sd_rounded_box(p, half_size, vec4<f32>(radius));
    if (d_box > 3.5 * sigma + 1.0) {
        return 0.0;
    }
    if (d_box < -3.5 * sigma - 1.0) {
        return 1.0;
    }
    let corner = min(radius, min(half_size.x, half_size.y));
    let low = p.y - half_size.y;
    let high = p.y + half_size.y;
    let start = clamp(-3.0 * sigma, low, high);
    let end = clamp(3.0 * sigma, low, high);
    let step_size = (end - start) * 0.25;
    if (step_size <= 1e-5) {
        return 0.0;
    }
    var y = start + step_size * 0.5;
    var value = 0.0;
    let inv_norm = 0.39894228 / sigma; // 1 / (sqrt(2*pi) * sigma)
    for (var i = 0u; i < 4u; i = i + 1u) {
        let g = exp(-0.5 * (y * y) / (sigma * sigma)) * inv_norm;
        value = value + shadow_x_integral(p.x, p.y - y, sigma, corner, half_size) * g * step_size;
        y = y + step_size;
    }
    return clamp(value, 0.0, 1.0);
}

fn hash21(p: vec2<f32>) -> f32 {
    let p3 = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
    let d = dot(p3, p3.yzx + vec3<f32>(33.33));
    return fract((p3.x + p3.y) * d);
}

fn premul(c: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(c.rgb * c.a, c.a);
}

fn unpack_color_2x16(hi: f32, lo: f32) -> vec4<f32> {
    let rg = u32(max(hi, 0.0) + 0.5);
    let ba = u32(max(lo, 0.0) + 0.5);
    return vec4<f32>(
        f32((rg >> 8u) & 255u) / 255.0,
        f32(rg & 255u) / 255.0,
        f32((ba >> 8u) & 255u) / 255.0,
        f32(ba & 255u) / 255.0,
    );
}

// ============================================================================
// 1. Unified SDF Quad Pipeline (Rect / RoundedRect / Gradient / Shadow / InnerShadow / Circle / Arc / Backdrop)
// ============================================================================

struct SdfQuadIn {
    @location(0) bounds: vec4<f32>,      // draw quad (x, y, w, h) in device px
    @location(1) shape_rect: vec4<f32>,  // shape rect (x, y, w, h) in device px
    @location(2) radii: vec4<f32>,       // (tl, tr, br, bl) in device px
    @location(3) clip_rect: vec4<f32>,   // rounded clip rect (x, y, w, h) in device px
    @location(4) params: vec4<f32>,      // x: clip_radius, y: border_width, z: blur_sigma, w: kind
    @location(5) color_a: vec4<f32>,     // fill / start / shadow / stroke color (straight RGBA)
    @location(6) color_b: vec4<f32>,     // gradient end / border color / arc params
    @location(7) aux: vec4<f32>,         // grad (x0,y0,x1,y1) | shadow (ox,oy,spread,0) | backdrop (time,variant,0,0)
}

struct SdfQuadOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) frag_pos: vec2<f32>,
    @location(1) shape_rect: vec4<f32>,
    @location(2) radii: vec4<f32>,
    @location(3) clip_rect: vec4<f32>,
    @location(4) params: vec4<f32>,
    @location(5) color_a: vec4<f32>,
    @location(6) color_b: vec4<f32>,
    @location(7) aux: vec4<f32>,
}

@vertex
fn vs_sdf_quad(@builtin(vertex_index) vid: u32, inst: SdfQuadIn) -> SdfQuadOut {
    let corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 1.0),
    );
    let uv = corners[vid];
    let pos = inst.bounds.xy + uv * inst.bounds.zw;
    let ndc = vec2<f32>(
        pos.x * u_viewport.inv_size.x * 2.0 - 1.0,
        1.0 - pos.y * u_viewport.inv_size.y * 2.0,
    );
    var out: SdfQuadOut;
    out.clip_pos = vec4<f32>(ndc, 0.0, 1.0);
    out.frag_pos = pos;
    out.shape_rect = inst.shape_rect;
    out.radii = inst.radii;
    out.clip_rect = inst.clip_rect;
    out.params = inst.params;
    out.color_a = inst.color_a;
    out.color_b = inst.color_b;
    out.aux = inst.aux;
    return out;
}

@fragment
fn fs_sdf_quad(in: SdfQuadOut) -> @location(0) vec4<f32> {
    let clip_a = eval_clip_alpha(in.frag_pos, in.clip_rect, in.params.x);
    if (clip_a <= 0.001) {
        discard;
    }

    let kind = u32(in.params.w + 0.5);
    let half_size = in.shape_rect.zw * 0.5;
    let center = in.shape_rect.xy + half_size;
    let local_p = in.frag_pos - center;

    // KIND 0: Filled rounded box (solid or linear gradient) + optional inset border
    if (kind == 0u) {
        let d_outer = sd_rounded_box(local_p, half_size, in.radii);
        let outer_cov = clamp(0.5 - d_outer, 0.0, 1.0);
        if (outer_cov <= 0.001) {
            discard;
        }
        let border_w = in.params.y;
        let grad_vec = in.aux.zw - in.aux.xy;
        let grad_len2 = dot(grad_vec, grad_vec);
        var fill_col = in.color_a;
        if (grad_len2 > 1e-4) {
            let t = clamp(dot(in.frag_pos - in.aux.xy, grad_vec) / grad_len2, 0.0, 1.0);
            fill_col = mix(in.color_a, in.color_b, t);
        }
        if (border_w > 0.0 && grad_len2 <= 1e-4) {
            // Solid fill + inset border in color_b
            let inner_half = max(half_size - vec2<f32>(border_w), vec2<f32>(0.0));
            let inner_radii = max(in.radii - vec4<f32>(border_w), vec4<f32>(0.0));
            let d_inner = sd_rounded_box(local_p, inner_half, inner_radii);
            let inner_cov = clamp(0.5 - d_inner, 0.0, 1.0);
            let border_cov = clamp(outer_cov - inner_cov, 0.0, 1.0);
            let p_fill = premul(vec4<f32>(fill_col.rgb, fill_col.a * inner_cov));
            let p_border = premul(vec4<f32>(in.color_b.rgb, in.color_b.a * border_cov));
            // Composite border over fill inside the outer AA edge
            let combined = p_border + p_fill * (1.0 - p_border.a);
            return combined * clip_a;
        }
        let out_col = vec4<f32>(fill_col.rgb, fill_col.a * outer_cov * clip_a);
        return premul(out_col);
    }

    // KIND 1: Analytic Gaussian outer drop shadow
    if (kind == 1u) {
        let offset = in.aux.xy;
        let spread = in.aux.z;
        let shadow_half = max(half_size + vec2<f32>(spread), vec2<f32>(0.5));
        let shadow_r = max(in.radii.x + spread, 0.0);
        let sigma = max(in.params.z * 0.5, 0.0);
        let alpha = rounded_box_shadow_alpha(local_p - offset, shadow_half, shadow_r, sigma);
        let final_a = in.color_a.a * alpha * clip_a;
        if (final_a <= 0.0005) {
            discard;
        }
        return premul(vec4<f32>(in.color_a.rgb, final_a));
    }

    // KIND 2: Analytic inner shadow / crisp inner bevel highlight (Figma I1 Well & E1/E2/E4 sheen)
    if (kind == 2u) {
        let d_outer = sd_rounded_box(local_p, half_size, in.radii);
        let inside_cov = clamp(0.5 - d_outer, 0.0, 1.0);
        if (inside_cov <= 0.001) {
            discard;
        }
        let offset = in.aux.xy;
        let spread = in.aux.z;
        let inner_half = max(half_size - vec2<f32>(spread), vec2<f32>(0.5));
        let inner_r = max(in.radii.x - spread, 0.0);
        let sigma = max(in.params.z * 0.5, 0.0);
        let hole = rounded_box_shadow_alpha(local_p - offset, inner_half, inner_r, sigma);
        let inner_alpha = clamp(1.0 - hole, 0.0, 1.0) * inside_cov;
        let final_a = in.color_a.a * inner_alpha * clip_a;
        if (final_a <= 0.0005) {
            discard;
        }
        return premul(vec4<f32>(in.color_a.rgb, final_a));
    }

    // KIND 3: Analytic Circle fill (border_w == 0) or Arc stroke (border_w > 0)
    if (kind == 3u) {
        let radius = in.radii.x;
        let stroke_w = in.params.y;
        let dist = length(local_p);
        if (stroke_w <= 0.0) {
            let cov = clamp(0.5 - (dist - radius), 0.0, 1.0);
            if (cov <= 0.001) {
                discard;
            }
            return premul(vec4<f32>(in.color_a.rgb, in.color_a.a * cov * clip_a));
        }
        // Arc stroke: aux.x = start_rad, aux.y = sweep_rad
        let start_a = in.aux.x;
        let sweep_a = in.aux.y;
        let ring_d = abs(dist - radius) - stroke_w * 0.5;
        let ring_cov = clamp(0.5 - ring_d, 0.0, 1.0);
        if (ring_cov <= 0.001) {
            discard;
        }
        var ang_cov = 1.0;
        let abs_sweep = abs(sweep_a);
        if (abs_sweep < 6.2830) {
            let tau = 6.2831853;
            let raw_a = atan2(local_p.y, local_p.x);
            var rel = raw_a - start_a;
            if (sweep_a < 0.0) {
                rel = -rel;
            }
            rel = rel - tau * floor(rel / tau);
            // Smooth AA along arc ends in pixel distance
            let arc_len_px = max(radius, 1.0);
            let aa_ang = 1.0 / arc_len_px;
            let d_start = min(rel, tau - rel);
            let inside = rel <= abs_sweep;
            let dist_to_end = select(
                min(rel - abs_sweep, tau - rel),
                min(rel, abs_sweep - rel),
                inside,
            );
            let signed_ang = select(-dist_to_end, dist_to_end, inside);
            ang_cov = clamp(0.5 + signed_ang / aa_ang, 0.0, 1.0);
            let _unused = d_start;
        }
        let final_a = in.color_a.a * ring_cov * ang_cov * clip_a;
        if (final_a <= 0.001) {
            discard;
        }
        return premul(vec4<f32>(in.color_a.rgb, final_a));
    }

    // KIND 5: Analytic anti-aliased round-capped line segment (aux = from.xy, to.xy; params.y = width)
    if (kind == 5u) {
        let a = in.aux.xy;
        let b = in.aux.zw;
        let pa = in.frag_pos - a;
        let ba = b - a;
        let denom = dot(ba, ba);
        let h = select(clamp(dot(pa, ba) / denom, 0.0, 1.0), 0.0, denom < 1e-6);
        let d = length(pa - ba * h) - in.params.y * 0.5;
        let cov = clamp(0.5 - d, 0.0, 1.0);
        let final_a = in.color_a.a * cov * clip_a;
        if (final_a <= 0.001) {
            discard;
        }
        return premul(vec4<f32>(in.color_a.rgb, final_a));
    }

    // KIND 6: Anodized Brushed Metal (anisotropic micro-streaks + SDF-conformal 1px top/bottom chamfers)
    if (kind == 6u) {
        let d_outer = sd_rounded_box(local_p, half_size, in.radii);
        let outer_cov = clamp(0.5 - d_outer, 0.0, 1.0);
        if (outer_cov <= 0.001) {
            discard;
        }
        let metal_base = mix(in.color_a.rgb, in.color_b.rgb, 0.22 * in.color_b.a);
        let uv = clamp((in.frag_pos - in.shape_rect.xy) / max(in.shape_rect.zw, vec2<f32>(1.0)), vec2<f32>(0.0), vec2<f32>(1.0));
        let diag = clamp(uv.x * 0.35 + uv.y * 0.65, 0.0, 1.0);
        let sheen = (1.0 - uv.y) * 0.032 - sin(diag * 3.14159265) * 0.018;

        let scale = max(in.params.z, 0.5);
        let lp = (in.frag_pos - in.shape_rect.xy) / scale;
        let row = floor(in.frag_pos.y - in.shape_rect.y);
        let x_cell = floor(lp.x * 0.04);
        let x_frac = fract(lp.x * 0.04);
        let x_smooth = x_frac * x_frac * (3.0 - 2.0 * x_frac);
        let n1 = mix(hash21(vec2<f32>(x_cell, row)), hash21(vec2<f32>(x_cell + 1.0, row)), x_smooth) - 0.5;

        let sx_cell = floor(lp.x * 0.015);
        let sx_frac = fract(lp.x * 0.015);
        let sx_smooth = sx_frac * sx_frac * (3.0 - 2.0 * sx_frac);
        let sy_row = floor(lp.y * 0.35);
        let n2 = mix(
            hash21(vec2<f32>(sx_cell, sy_row + 19.0)),
            hash21(vec2<f32>(sx_cell + 1.0, sy_row + 19.0)),
            sx_smooth,
        ) - 0.5;

        let grain_strength = in.params.y;
        let brush = (n1 * 0.65 + n2 * 0.35) * grain_strength * 0.07;
        var rgb = clamp(metal_base + vec3<f32>(sheen + brush), vec3<f32>(0.0), vec3<f32>(1.0));

        let chamfer_px = max(1.0, scale);
        var top_mask = 0.0;
        var bot_mask = 0.0;
        if (in.shape_rect.w >= chamfer_px) {
            let hole_top = clamp(0.5 - sd_rounded_box(local_p - vec2<f32>(0.0, chamfer_px), half_size, in.radii), 0.0, 1.0);
            top_mask = clamp(1.0 - hole_top, 0.0, 1.0);
        }
        if (in.shape_rect.w >= 2.0 * chamfer_px) {
            let hole_bot = clamp(0.5 - sd_rounded_box(local_p - vec2<f32>(0.0, -chamfer_px), half_size, in.radii), 0.0, 1.0);
            bot_mask = clamp(1.0 - hole_bot, 0.0, 1.0);
        }
        let c_light = unpack_color_2x16(in.aux.x, in.aux.y);
        let c_shade = unpack_color_2x16(in.aux.z, in.aux.w);
        rgb = mix(rgb, c_light.rgb, c_light.a * top_mask);
        rgb = mix(rgb, c_shade.rgb, c_shade.a * bot_mask);
        return premul(vec4<f32>(rgb, in.color_a.a * outer_cov * clip_a));
    }

    // KIND 7: Glaze Ceramic Cap (pseudo-dome normal, studio key light, SDF-conformal top/bottom catchlights)
    if (kind == 7u) {
        let d_outer = sd_rounded_box(local_p, half_size, in.radii);
        let outer_cov = clamp(0.5 - d_outer, 0.0, 1.0);
        if (outer_cov <= 0.001) {
            discard;
        }
        let n = clamp(local_p / max(half_size, vec2<f32>(1.0)), vec2<f32>(-1.0), vec2<f32>(1.0));
        let nz = sqrt(max(0.0, 1.0 - dot(n, n) * 0.58));
        let N = normalize(vec3<f32>(n.x * 0.52, n.y * 0.52, nz));
        let L = normalize(vec3<f32>(-0.32, -0.68, 0.66));
        let H = normalize(L + vec3<f32>(0.0, 0.0, 1.0));
        let diff = clamp(dot(N, L) * 0.5 + 0.5, 0.0, 1.0);
        let gloss = max(in.params.y, 1.0);
        let spec = pow(max(dot(N, H), 0.0), gloss);
        let hi_strength = in.color_b.a;
        var rgb = mix(in.color_a.rgb, in.color_b.rgb, clamp(diff * 0.58 * hi_strength, 0.0, 1.0));
        rgb = clamp(rgb + in.color_b.rgb * (spec * 0.22 * hi_strength), vec3<f32>(0.0), vec3<f32>(1.0));

        let scale = max(in.params.z, 0.5);
        let rim_px = max(1.0, scale);
        var top_mask = 0.0;
        var bot_mask = 0.0;
        if (in.shape_rect.w >= rim_px) {
            let hole_top = clamp(0.5 - sd_rounded_box(local_p - vec2<f32>(0.0, rim_px), half_size, in.radii), 0.0, 1.0);
            top_mask = clamp(1.0 - hole_top, 0.0, 1.0);
        }
        if (in.shape_rect.w >= 2.0 * rim_px) {
            let hole_bot = clamp(0.5 - sd_rounded_box(local_p + vec2<f32>(0.0, rim_px), half_size, in.radii), 0.0, 1.0);
            bot_mask = clamp(1.0 - hole_bot, 0.0, 1.0);
        }
        let c_rim_light = unpack_color_2x16(in.aux.x, in.aux.y);
        let c_rim_shade = unpack_color_2x16(in.aux.z, in.aux.w);
        rgb = mix(rgb, c_rim_light.rgb, c_rim_light.a * top_mask);
        rgb = mix(rgb, c_rim_shade.rgb, c_rim_shade.a * bot_mask);
        return premul(vec4<f32>(rgb, in.color_a.a * outer_cov * clip_a));
    }

    // KIND 4: Procedural GPU Atmosphere Backdrop (0=Day paper, 1=Night moonlit, 2=Meadow, 3=Tide ocean)
    let d_bg = sd_rounded_box(local_p, half_size, in.radii);
    let bg_cov = clamp(0.5 - d_bg, 0.0, 1.0);
    if (bg_cov <= 0.001) {
        discard;
    }
    let uv = clamp((in.frag_pos - in.shape_rect.xy) / max(in.shape_rect.zw, vec2<f32>(1.0)), vec2<f32>(0.0), vec2<f32>(1.0));
    let time = select(in.aux.x, u_viewport.flags.z, u_viewport.flags.y > 0.5);
    let variant = u32(in.aux.y + 0.5);
    var rgb = mix(in.color_a.rgb, in.color_b.rgb, uv.y);

    if (variant == 0u) {
        // Day neutral Swiss paper: calm skylight + ultra-subtle paper grain (<= 0.02)
        let light = exp(-dot(uv - vec2<f32>(0.18, 0.08), uv - vec2<f32>(0.18, 0.08)) * 2.2);
        let grain = (hash21(floor(in.frag_pos)) - 0.5) * 0.008;
        rgb = clamp(rgb + vec3<f32>(0.014 * light) + vec3<f32>(grain), vec3<f32>(0.0), vec3<f32>(1.0));
    } else if (variant == 1u) {
        // Night cool moonlit obsidian: restrained lunar gradient + whisper mist (<= 0.02)
        let moon = exp(-dot(uv - vec2<f32>(0.72, 0.12), uv - vec2<f32>(0.72, 0.12)) * 3.4);
        let mist = sin(uv.x * 5.0 + time * 0.25) * 0.5 + 0.5;
        rgb = clamp(rgb + vec3<f32>(0.012, 0.016, 0.020) * moon + vec3<f32>(0.006, 0.009, 0.014) * mist * (1.0 - uv.y), vec3<f32>(0.0), vec3<f32>(1.0));
    } else if (variant == 2u) {
        // Meadow restrained studio linen: subtle daylight wash (<= 0.02)
        let sun = exp(-dot(uv - vec2<f32>(0.25, 0.15), uv - vec2<f32>(0.25, 0.15)) * 2.6);
        let sway = sin(uv.x * 4.5 + uv.y * 2.2 + time * 0.35) * 0.5 + 0.5;
        rgb = clamp(rgb + vec3<f32>(0.016, 0.018, 0.010) * sun + vec3<f32>(0.008, 0.010, 0.006) * sway, vec3<f32>(0.0), vec3<f32>(1.0));
    } else {
        // Tide calm mineral mist: subtle animated sea drift clamped to <= 0.02 modulation
        let deep_ocean = vec3<f32>(0.047, 0.094, 0.129);
        let mid_teal = vec3<f32>(0.114, 0.400, 0.439);
        let sea_crest = vec3<f32>(0.90, 0.955, 0.965);
        let phase = time * 0.392699; // 2*PI / 16.0s
        let base_grad = mix(in.color_a.rgb, mix(in.color_b.rgb, mid_teal, 0.02), smoothstep(0.0, 1.0, uv.y));
        let v_d = uv - vec2<f32>(0.5, 0.4);
        let depth = clamp(0.02 * smoothstep(0.15, 1.0, uv.y) + 0.01 * dot(v_d, v_d), 0.0, 0.02);
        rgb = mix(base_grad, deep_ocean, depth);

        let s1 = sin(uv.x * 3.2 - uv.y * 1.4 + phase + sin(uv.y * 2.1 - phase * 0.5) * 0.45);
        let s2 = sin(uv.x * 5.6 + uv.y * 2.3 - phase + 1.1);
        let h = clamp((s1 * 0.62 + s2 * 0.38) * 0.5 + 0.5, 0.0, 1.0);
        let trough = pow(1.0 - h, 1.8);
        rgb = mix(rgb, mix(mid_teal, deep_ocean, 0.55), trough * 0.02);

        let c1 = sin(uv.x * 7.5 + uv.y * 3.8 + phase);
        let c2 = cos(uv.x * 5.2 - uv.y * 6.4 - phase * 0.7 + s1 * 0.6);
        let caustic = pow(clamp((c1 * c2) * 0.5 + 0.5, 0.0, 1.0), 3.0);
        let crest = smoothstep(0.66, 0.94, h);
        let light_mask = 0.35 + 0.65 * (1.0 - uv.y);
        rgb = mix(rgb, sea_crest, (crest * 0.015 + caustic * 0.005) * light_mask);

        let s_d = uv - vec2<f32>(0.28, 0.12);
        let sun = exp(-dot(s_d, s_d) * 2.8);
        rgb = mix(rgb, sea_crest, sun * 0.02);
    }
    return premul(vec4<f32>(rgb, in.color_a.a * bg_cov * clip_a));
}

// ============================================================================
// 2. Atlas / Textured Quad Pipeline (R8 Glyph Masks, Tiled Masks, RGBA Bitmaps)
// ============================================================================

@group(1) @binding(0)
var t_atlas_r8: texture_2d<f32>;
@group(1) @binding(1)
var t_atlas_rgba: texture_2d<f32>;
@group(1) @binding(2)
var s_linear: sampler;
@group(1) @binding(3)
var s_nearest: sampler;

struct AtlasQuadIn {
    @location(0) bounds: vec4<f32>,      // screen rect (x, y, w, h) in device px
    @location(1) uv_rect: vec4<f32>,     // normalized atlas rect (u0, v0, uw, vh)
    @location(2) clip_rect: vec4<f32>,   // rounded clip rect (x, y, w, h) in device px
    @location(3) params: vec4<f32>,      // x: clip_radius, y: mode (0=R8, 1=R8 tiled, 2=RGBA linear, 3=RGBA nearest), z: tile_w, w: tile_h
    @location(4) color: vec4<f32>,       // tint color (straight RGBA)
}

struct AtlasQuadOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) frag_pos: vec2<f32>,
    @location(1) local_uv: vec2<f32>,
    @location(2) uv_rect: vec4<f32>,
    @location(3) clip_rect: vec4<f32>,
    @location(4) params: vec4<f32>,
    @location(5) color: vec4<f32>,
}

@vertex
fn vs_atlas_quad(@builtin(vertex_index) vid: u32, inst: AtlasQuadIn) -> AtlasQuadOut {
    let corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 1.0),
    );
    let uv = corners[vid];
    let pos = inst.bounds.xy + uv * inst.bounds.zw;
    let ndc = vec2<f32>(
        pos.x * u_viewport.inv_size.x * 2.0 - 1.0,
        1.0 - pos.y * u_viewport.inv_size.y * 2.0,
    );
    var out: AtlasQuadOut;
    out.clip_pos = vec4<f32>(ndc, 0.0, 1.0);
    out.frag_pos = pos;
    out.local_uv = uv;
    out.uv_rect = inst.uv_rect;
    out.clip_rect = inst.clip_rect;
    out.params = inst.params;
    out.color = inst.color;
    return out;
}

@fragment
fn fs_atlas_quad(in: AtlasQuadOut) -> @location(0) vec4<f32> {
    let clip_a = eval_clip_alpha(in.frag_pos, in.clip_rect, in.params.x);
    if (clip_a <= 0.001) {
        discard;
    }
    let mode = u32(in.params.y + 0.5);
    if (mode == 0u) {
        let uv = in.uv_rect.xy + in.local_uv * in.uv_rect.zw;
        let raw_cov = textureSample(t_atlas_r8, s_nearest, uv).r;
        // Luminance-adaptive stem darkening: dark ink gets firmer edges on light paper,
        // bright ink avoids halo bloom on dark studio surfaces.
        let luma = dot(in.color.rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
        let gamma = mix(0.78, 0.92, clamp(luma, 0.0, 1.0));
        let cov = pow(clamp(raw_cov, 0.0, 1.0), gamma);
        let a = in.color.a * cov * clip_a;
        if (a <= 0.001) {
            discard;
        }
        return premul(vec4<f32>(in.color.rgb, a));
    }
    if (mode == 1u) {
        let tile_size = max(vec2<f32>(in.params.z, in.params.w), vec2<f32>(1.0));
        let tiled = fract(in.frag_pos / tile_size);
        let uv = in.uv_rect.xy + tiled * in.uv_rect.zw;
        let cov = textureSample(t_atlas_r8, s_nearest, uv).r;
        let a = in.color.a * cov * clip_a;
        if (a <= 0.001) {
            discard;
        }
        return premul(vec4<f32>(in.color.rgb, a));
    }
    let uv = in.uv_rect.xy + in.local_uv * in.uv_rect.zw;
    let texel = select(
        textureSample(t_atlas_rgba, s_linear, uv),
        textureSample(t_atlas_rgba, s_nearest, uv),
        mode == 3u,
    );
    return texel * clip_a;
}

// ============================================================================
// 3. Vector Path / Line / EQ Curve / Polygon Tessellated Mesh Pipeline
// ============================================================================

struct PathVertexIn {
    @location(0) pos: vec2<f32>,
    @location(1) color: vec4<f32>,      // straight RGBA
    @location(2) clip_rect: vec4<f32>,
    @location(3) clip_radius: f32,
}

struct PathVertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) frag_pos: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) clip_rect: vec4<f32>,
    @location(3) clip_radius: f32,
}

@vertex
fn vs_path(in: PathVertexIn) -> PathVertexOut {
    let ndc = vec2<f32>(
        in.pos.x * u_viewport.inv_size.x * 2.0 - 1.0,
        1.0 - in.pos.y * u_viewport.inv_size.y * 2.0,
    );
    var out: PathVertexOut;
    out.clip_pos = vec4<f32>(ndc, 0.0, 1.0);
    out.frag_pos = in.pos;
    out.color = in.color;
    out.clip_rect = in.clip_rect;
    out.clip_radius = in.clip_radius;
    return out;
}

@fragment
fn fs_path(in: PathVertexOut) -> @location(0) vec4<f32> {
    let clip_a = eval_clip_alpha(in.frag_pos, in.clip_rect, in.clip_radius);
    let a = in.color.a * clip_a;
    if (a <= 0.001) {
        discard;
    }
    return premul(vec4<f32>(in.color.rgb, a));
}

// ============================================================================
// 4. Dual Kawase Backdrop Blur, Offscreen Layer Composite & Final Swapchain Present
// ============================================================================

struct BlurUniform {
    texel_size: vec2<f32>,
    offset: f32,
    opacity: f32,
    region: vec4<f32>,      // (x, y, w, h) in device px for clipped blit
    clip_rect: vec4<f32>,   // rounded clip rect (x, y, w, h)
    clip_radius: f32,
    srgb_encode: f32,
    _pad0: f32,
    _pad1: f32,
}

@group(0) @binding(0)
var<uniform> u_blur: BlurUniform;
@group(0) @binding(1)
var t_src: texture_2d<f32>;
@group(0) @binding(2)
var s_src: sampler;

struct FullscreenOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_fullscreen(@builtin(vertex_index) vid: u32) -> FullscreenOut {
    // Fullscreen triangle covering [-1, 1] x [-1, 1]
    let pos = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    )[vid];
    var out: FullscreenOut;
    out.clip_pos = vec4<f32>(pos, 0.0, 1.0);
    out.uv = vec2<f32>(pos.x * 0.5 + 0.5, 0.5 - pos.y * 0.5);
    return out;
}

@fragment
fn fs_kawase_down(in: FullscreenOut) -> @location(0) vec4<f32> {
    let hp = u_blur.texel_size * u_blur.offset;
    var sum = textureSample(t_src, s_src, in.uv) * 4.0;
    sum = sum + textureSample(t_src, s_src, in.uv - hp);
    sum = sum + textureSample(t_src, s_src, in.uv + hp);
    sum = sum + textureSample(t_src, s_src, in.uv + vec2<f32>(hp.x, -hp.y));
    sum = sum + textureSample(t_src, s_src, in.uv - vec2<f32>(hp.x, -hp.y));
    return sum * 0.125;
}

@fragment
fn fs_kawase_up(in: FullscreenOut) -> @location(0) vec4<f32> {
    let hp = u_blur.texel_size * u_blur.offset;
    var sum = textureSample(t_src, s_src, in.uv + vec2<f32>(-hp.x * 2.0, 0.0));
    sum = sum + textureSample(t_src, s_src, in.uv + vec2<f32>(-hp.x, hp.y)) * 2.0;
    sum = sum + textureSample(t_src, s_src, in.uv + vec2<f32>(0.0, hp.y * 2.0));
    sum = sum + textureSample(t_src, s_src, in.uv + vec2<f32>(hp.x, hp.y)) * 2.0;
    sum = sum + textureSample(t_src, s_src, in.uv + vec2<f32>(hp.x * 2.0, 0.0));
    sum = sum + textureSample(t_src, s_src, in.uv + vec2<f32>(hp.x, -hp.y)) * 2.0;
    sum = sum + textureSample(t_src, s_src, in.uv + vec2<f32>(0.0, -hp.y * 2.0));
    sum = sum + textureSample(t_src, s_src, in.uv + vec2<f32>(-hp.x, -hp.y)) * 2.0;
    return sum / 12.0;
}

@fragment
fn fs_blit_region(in: FullscreenOut) -> @location(0) vec4<f32> {
    let frag_pos = in.clip_pos.xy;
    let r = u_blur.region;
    if (frag_pos.x < r.x || frag_pos.y < r.y || frag_pos.x > r.x + r.z || frag_pos.y > r.y + r.w) {
        discard;
    }
    let clip_a = eval_clip_alpha(frag_pos, u_blur.clip_rect, u_blur.clip_radius);
    if (clip_a <= 0.001) {
        discard;
    }
    let texel = textureSample(t_src, s_src, in.uv);
    let eff = u_blur.opacity * clip_a;
    // Output premultiplied alpha so anti-aliased rounded corners blend cleanly over the unblurred exterior.
    return vec4<f32>(texel.rgb * eff, eff);
}

fn srgb_channel_to_linear(c: f32) -> f32 {
    if (c <= 0.04045) {
        return c / 12.92;
    }
    return pow((c + 0.055) / 1.055, 2.4);
}

@fragment
fn fs_present(in: FullscreenOut) -> @location(0) vec4<f32> {
    let texel = textureSample(t_src, s_src, in.uv);
    if (u_blur.srgb_encode > 0.5) {
        return vec4<f32>(
            srgb_channel_to_linear(texel.r),
            srgb_channel_to_linear(texel.g),
            srgb_channel_to_linear(texel.b),
            texel.a,
        );
    }
    return texel;
}
