pub const RECT_SHADER: &str = r#"
struct Viewport {
    size: vec2<f32>,
    _pad: vec2<f32>,
};
@group(0) @binding(0) var<uniform> viewport: Viewport;

struct Instance {
    @location(0) rect: vec4<f32>,
    @location(1) color: vec4<f32>,
};

struct VsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
};

const CORNERS = array<vec2<f32>, 6>(
    vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
    vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
);

@vertex
fn vs_main(@builtin(vertex_index) vidx: u32, instance: Instance) -> VsOut {
    let corner = CORNERS[vidx];
    let px = instance.rect.xy + corner * instance.rect.zw;
    let ndc = (px / viewport.size) * 2.0 - 1.0;
    var out: VsOut;
    out.position = vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
    out.color = instance.color;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    return in.color;
}
"#;

/// A rounded box, filled or stroked, evaluated as a signed distance field over its bounding quad
/// for a 1px-antialiased edge.
pub const SHAPE_SHADER: &str = r#"
struct Viewport {
    size: vec2<f32>,
    _pad: vec2<f32>,
};
@group(0) @binding(0) var<uniform> viewport: Viewport;

struct Instance {
    @location(0) rect: vec4<f32>,
    @location(1) color: vec4<f32>,
    @location(2) shape: vec4<f32>,
};

struct VsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) half_size: vec2<f32>,
    @location(3) shape: vec3<f32>,
};

const CORNERS = array<vec2<f32>, 6>(
    vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(-1.0, 1.0),
    vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0),
);

@vertex
fn vs_main(@builtin(vertex_index) vidx: u32, instance: Instance) -> VsOut {
    let corner = CORNERS[vidx];
    let half_size = instance.rect.zw * 0.5;
    // Room for the stroke past the outline and the antialiased edge.
    let reach = half_size + vec2<f32>(instance.shape.y * 0.5 + 1.0 + instance.shape.z * 3.0);
    let local = corner * reach;
    let px = instance.rect.xy + half_size + local;
    let ndc = (px / viewport.size) * 2.0 - 1.0;
    var out: VsOut;
    out.position = vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
    out.local = local;
    out.color = instance.color;
    out.half_size = half_size;
    out.shape = instance.shape.xyz;
    return out;
}

// Area of a pixel inside an edge `u` px away along unit normal `n`, as the CPU's circle.
fn edge_area(u: f32, n: vec2<f32>) -> f32 {
    let na = max(n.x, n.y);
    let nb = max(min(n.x, n.y), 0.000001);
    if (abs(u) <= (na - nb) * 0.5) {
        return clamp(0.5 + u / na, 0.0, 1.0);
    }
    let c = max((na + nb) * 0.5 - abs(u), 0.0);
    let corner = c * c / (2.0 * na * nb);
    return select(corner, 1.0 - corner, u > 0.0);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let r = clamp(in.shape.x, 0.0, min(in.half_size.x, in.half_size.y));
    let q = abs(in.local) - in.half_size + r;
    var d = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
    // A stroke is centred on the outline.
    if (in.shape.y > 0.0) {
        d = abs(d) - in.shape.y * 0.5;
    }
    var alpha = clamp(0.5 - d, 0.0, 1.0);
    // Rounded: the exact area under the edge's tangent line, as the CPU's circle.
    if (in.shape.x > 0.0) {
        let m = max(q, vec2<f32>(0.0));
        let len = length(m);
        var n = select(vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0), q.y > q.x);
        if (len > 0.0001) {
            n = m / len;
        }
        let base = len + min(max(q.x, q.y), 0.0) - r;
        let half = in.shape.y * 0.5;
        alpha = edge_area(half - base, n);
        if (in.shape.y > 0.0) {
            alpha = alpha - edge_area(-half - base, n);
        }
    }
    // Square corners: the exact area the box covers, as the CPU, not distance to the corner.
    if (in.shape.x <= 0.0) {
        let a = abs(in.local);
        let ho = in.half_size + in.shape.y * 0.5;
        let o = clamp(min(ho, a + 0.5) - max(-ho, a - 0.5), vec2<f32>(0.0), vec2<f32>(1.0));
        alpha = o.x * o.y;
        if (in.shape.y > 0.0) {
            let hi = max(in.half_size - in.shape.y * 0.5, vec2<f32>(0.0));
            let i = clamp(min(hi, a + 0.5) - max(-hi, a - 0.5), vec2<f32>(0.0), vec2<f32>(1.0));
            alpha = alpha - i.x * i.y;
        }
    }
    if (in.shape.z > 0.0) {
        let x = abs(d) / (in.shape.z * 1.41421356);
        let t = 1.0 / (1.0 + 0.3275911 * x);
        let tail = 0.5 * t * (0.254829592 + t * (-0.284496736 + t * (1.421413741 + t * (-1.453152027 + t * 1.061405429)))) * exp(-x * x);
        alpha = select(tail, 1.0 - tail, d < 0.0);
    }
    if (alpha <= 0.0) {
        discard;
    }
    return vec4<f32>(in.color.rgb, in.color.a * alpha);
}
"#;

/// Finds a pixel's offset as the CPU's `Shade` does, then its colour in the table (group 1), under
/// the mask (group 2) when it has one.
pub const GRADIENT_SHADER: &str = r#"
struct Viewport {
    size: vec2<f32>,
    _pad: vec2<f32>,
};
@group(0) @binding(0) var<uniform> viewport: Viewport;
@group(1) @binding(0) var table_tex: texture_2d<f32>;
@group(1) @binding(1) var table_sampler: sampler;
@group(2) @binding(0) var mask_tex: texture_2d<f32>;
@group(2) @binding(1) var mask_sampler: sampler;

struct Instance {
    @location(0) rect: vec4<f32>,
    @location(1) across: vec4<f32>,
    @location(2) down: vec4<f32>,
    @location(3) args: vec4<f32>,
    @location(4) uv: vec4<f32>,
};

struct VsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) px: vec2<f32>,
    @location(1) @interpolate(flat) across: vec4<f32>,
    @location(2) @interpolate(flat) down: vec4<f32>,
    @location(3) @interpolate(flat) args: vec4<f32>,
    @location(4) uv: vec2<f32>,
};

const CORNERS = array<vec2<f32>, 6>(
    vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
    vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
);

@vertex
fn vs_main(@builtin(vertex_index) vidx: u32, instance: Instance) -> VsOut {
    let corner = CORNERS[vidx];
    let px = instance.rect.xy + corner * instance.rect.zw;
    let ndc = (px / viewport.size) * 2.0 - 1.0;
    var out: VsOut;
    out.position = vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
    out.px = px;
    out.across = instance.across;
    out.down = instance.down;
    out.args = instance.args;
    out.uv = mix(instance.uv.xy, instance.uv.zw, corner);
    return out;
}

// The larger t whose circle goes through q. The second is 0 for none.
fn on_cone(q: vec2<f32>, args: vec4<f32>) -> vec2<f32> {
    let a = dot(args.xy, args.xy) - args.w * args.w;
    let b = dot(q, args.xy) + args.z * args.w;
    let c = dot(q, q) - args.z * args.z;
    let under = b * b - a * c;
    if (under < 0.0) {
        return vec2<f32>(0.0);
    }
    let sum = b + select(sqrt(under), -sqrt(under), b < 0.0);
    var one = 0.0;
    if (sum != 0.0) {
        one = c / sum;
    }
    var other = one;
    if (abs(a) > 0.000001) {
        other = sum / a;
    }
    let high = max(one, other);
    if (args.z + args.w * high >= 0.0) {
        return vec2<f32>(high, 1.0);
    }
    let low = min(one, other);
    return vec2<f32>(low, select(0.0, 1.0, args.z + args.w * low >= 0.0));
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let code = u32(in.across.w + 0.5);
    var alpha = in.down.w;
    if (code >= 32u) {
        alpha = alpha * textureSampleLevel(mask_tex, mask_sampler, in.uv, 0.0).a;
    }
    let q = vec2<f32>(dot(in.across.xy, in.px) + in.across.z, dot(in.down.xy, in.px) + in.down.z);
    var t = q.x;
    switch (code & 3u) {
        case 1u: {
            t = length(q) * in.args.x + in.args.y;
        }
        case 2u: {
            let turn = atan2(q.y, q.x) / 6.28318531;
            t = select(turn, turn + 1.0, turn < 0.0) * in.args.x;
        }
        case 3u: {
            let found = on_cone(q, in.args);
            t = found.x;
            alpha = alpha * found.y;
        }
        default: {}
    }
    if (alpha <= 0.0) {
        discard;
    }
    switch ((code >> 2u) & 3u) {
        case 1u: {
            t = t - floor(t);
        }
        case 2u: {
            t = 1.0 - abs(2.0 * (t * 0.5 - floor(t * 0.5)) - 1.0);
        }
        default: {
            t = clamp(t, 0.0, 1.0);
        }
    }
    let steps = select(256.0, 1024.0, ((code >> 4u) & 1u) == 1u);
    let u = (floor(t * (steps - 1.0) + 0.5) + 0.5) / steps;
    let color = textureSampleLevel(table_tex, table_sampler, vec2<f32>(u, 0.5), 0.0);
    return vec4<f32>(color.rgb, color.a * alpha);
}
"#;

/// Samples an RGBA image over its rect, `uv` picking the part of the texture shown, tinted (for
/// opacity) by `tint`.
pub const IMAGE_SHADER: &str = r#"
struct Viewport {
    size: vec2<f32>,
    _pad: vec2<f32>,
};
@group(0) @binding(0) var<uniform> viewport: Viewport;
@group(1) @binding(0) var image_tex: texture_2d<f32>;
@group(1) @binding(1) var image_sampler: sampler;

struct Instance {
    @location(0) rect: vec4<f32>,
    @location(1) uv: vec4<f32>,
    @location(2) tint: vec4<f32>,
    @location(3) sampling: vec4<f32>,
    @location(4) affine: vec4<f32>,
};

struct VsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) tint: vec4<f32>,
    @location(2) sampling: vec4<f32>,
    @location(3) @interpolate(flat) region: vec4<f32>,
};

const CORNERS = array<vec2<f32>, 6>(
    vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
    vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
);

@vertex
fn vs_main(@builtin(vertex_index) vidx: u32, instance: Instance) -> VsOut {
    let corner = CORNERS[vidx];
    let px = instance.rect.xy + corner * instance.rect.zw + vec2<f32>(corner.y * instance.affine.y, corner.x * instance.affine.x);
    let ndc = (px / viewport.size) * 2.0 - 1.0;
    var out: VsOut;
    out.position = vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
    out.uv = mix(instance.uv.xy, instance.uv.zw, corner);
    out.tint = instance.tint;
    out.sampling = instance.sampling;
    out.region = instance.uv;
    return out;
}

fn texel(at: vec2<f32>, size: vec2<f32>) -> vec4<f32> {
    let c = textureSampleLevel(image_tex, image_sampler, (at + 0.5) / size, 0.0);
    return vec4<f32>(c.rgb * c.a, c.a);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    // Taps stay in the source rect's texels and mix premultiplied, as the CPU.
    let size = in.sampling.xy;
    let lo = floor(min(in.region.xy, in.region.zw) * size + 0.001);
    let hi = max(ceil(max(in.region.xy, in.region.zw) * size - 0.001) - 1.0, lo);
    let filtered = textureSample(image_tex, image_sampler, in.uv);
    var color: vec4<f32>;
    if (in.sampling.w > 0.5) {
        color = filtered;
    } else if (in.sampling.z > 0.5) {
        color = textureSampleLevel(image_tex, image_sampler, (clamp(floor(in.uv * size), lo, hi) + 0.5) / size, 0.0);
    } else {
        let p = in.uv * size - 0.5;
        let f = floor(p);
        let t = p - f;
        let a = clamp(f, lo, hi);
        let b = clamp(f + 1.0, lo, hi);
        let top = mix(texel(a, size), texel(vec2<f32>(b.x, a.y), size), t.x);
        let bottom = mix(texel(vec2<f32>(a.x, b.y), size), texel(b, size), t.x);
        let m = mix(top, bottom, t.y);
        color = vec4<f32>(m.rgb / max(m.a, 0.000001), m.a);
    }
    return color * in.tint;
}
"#;

/// Draws a glyph run from its coverage mask: the mask's alpha is how much of each pixel the text
/// covers, painted in `color`.
pub const TEXT_SHADER: &str = r#"
struct Viewport {
    size: vec2<f32>,
    _pad: vec2<f32>,
};
@group(0) @binding(0) var<uniform> viewport: Viewport;
@group(1) @binding(0) var mask_tex: texture_2d<f32>;
@group(1) @binding(1) var mask_sampler: sampler;

struct Instance {
    @location(0) rect: vec4<f32>,
    @location(1) color: vec4<f32>,
};

struct VsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
};

const CORNERS = array<vec2<f32>, 6>(
    vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
    vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
);

@vertex
fn vs_main(@builtin(vertex_index) vidx: u32, instance: Instance) -> VsOut {
    let corner = CORNERS[vidx];
    let px = instance.rect.xy + corner * instance.rect.zw;
    let ndc = (px / viewport.size) * 2.0 - 1.0;
    var out: VsOut;
    out.position = vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
    out.uv = corner;
    out.color = instance.color;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let coverage = textureSample(mask_tex, mask_sampler, in.uv).a;
    return vec4<f32>(in.color.rgb, in.color.a * coverage);
}
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use wgpu::naga::front::wgsl;
    use wgpu::naga::valid::{Capabilities, ValidationFlags, Validator};

    #[test]
    fn every_shader_parses_and_validates() {
        for (name, source) in [
            ("rect", RECT_SHADER),
            ("shape", SHAPE_SHADER),
            ("gradient", GRADIENT_SHADER),
            ("image", IMAGE_SHADER),
            ("mip", super::super::backend::MIP_SHADER),
            ("text", TEXT_SHADER),
        ] {
            let module = wgsl::parse_str(source).unwrap_or_else(|e| panic!("{name}: {e}"));
            Validator::new(ValidationFlags::all(), Capabilities::all())
                .validate(&module)
                .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        }
    }
}
