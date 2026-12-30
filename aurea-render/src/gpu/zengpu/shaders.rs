//! The painter's shaders, in ZSL.

use zengpu::shader::{ZslShader, zsl_shader};

/// Integrates flattened path edges over each pixel on the GPU. Each edge adds
/// the area to its right; winding/even-odd coverage is then quantized per path,
/// matching the CPU clip stack's order of intersections.
pub const CLIP_MASK: ZslShader = zsl_shader!(
    push P { paths: u32 }
    @workgroup_size(8, 8)
    kernel clip_mask(edges: device buffer<f32>, dst: image, p: P, id: global_id) {
        let x = id.x
        let y = id.y
        if x < dst.width() && y < dst.height() {
            let at: u32 = 0
            let coverage = 255.0
            for path in 0..p.paths {
                let count = u32(edges[at])
                let even = edges[at + 1]
                at = at + 2
                let sum = 0.0
                for i in 0..count {
                    let e = at + i * 5
                    let top = max(f32(y), edges[e])
                    let bottom = min(f32(y + 1), edges[e + 1])
                    if bottom > top {
                        let height = bottom - top
                        let a = f32(x + 1) - (edges[e + 2] + (top - edges[e]) * edges[e + 3])
                        let b = f32(x + 1) - (edges[e + 2] + (bottom - edges[e]) * edges[e + 3])
                        let area = 0.0
                        if a >= 1.0 && b >= 1.0 {
                            area = height
                        } else {
                            if a > 0.0 || b > 0.0 {
                                if abs(b - a) < 0.000001 {
                                    area = height * clamp((a + b) * 0.5, 0.0, 1.0)
                                } else {
                                    let ha = 0.0
                                    let hb = 0.0
                                    if a >= 1.0 { ha = a - 0.5 } else { if a > 0.0 { ha = a * a * 0.5 } }
                                    if b >= 1.0 { hb = b - 0.5 } else { if b > 0.0 { hb = b * b * 0.5 } }
                                    area = height * (hb - ha) / (b - a)
                                }
                            }
                        }
                        sum = sum + area * edges[e + 4]
                    }
                }
                at = at + count * 5
                let cov = min(abs(sum), 1.0)
                if even > 0.5 {
                    let folded = abs(sum) - floor(abs(sum) * 0.5) * 2.0
                    cov = 1.0 - abs(folded - 1.0)
                }
                let mask = floor(clamp(cov, 0.0, 1.0) * 255.0 + 0.5)
                coverage = floor(coverage * mask / 255.0 + 0.5)
            }
            dst.store(x, y, 1.0, 1.0, 1.0, coverage / 255.0)
        }
    }
);

pub const RECT_VERT: ZslShader = zsl_shader!(
    push Pc { viewport: f32x2 }
    vertex rect_vs(
        @location(0) rect: f32x4,
        @location(1) color: f32x4,
        vi: vertex_index,
        pc: Pc,
    ) -> (f32x4, f32x4, f32x2) {
        let corner = f32x2(f32((26 >> vi) & 1), f32((52 >> vi) & 1))
        let px = rect.xy + corner * rect.zw
        (f32x4((px / pc.viewport * 2.0 - 1.0) * f32x2(1.0, -1.0), 0.0, 1.0), color, px)
    }
);

pub const RECT_FRAG: ZslShader = zsl_shader!(
    push Pc { viewport: f32x2, mask_origin: f32x2, mask_size: f32x2, mask_on: u32, linear: u32, mask_slot: u32, slot: u32 }
    fragment rect_fs(@location(0) color: f32x4, @location(1) px: f32x2, tex: textures, pc: Pc) -> f32x4 {
        let clip_cov = 1.0
        if pc.mask_on != 0 {
            clip_cov = tex[pc.mask_slot].sample_level((px - pc.mask_origin) / pc.mask_size, 0.0).a
        }
        if clip_cov <= 0.0 { discard }
        let rgb = color.rgb
        if pc.linear != 0 {
            rgb = mix(rgb / 12.92, pow((rgb + 0.055) / 1.055, f32x3(2.4, 2.4, 2.4)), step(f32x3(0.04045, 0.04045, 0.04045), rgb))
        }
        f32x4(rgb, color.a * clip_cov)
    }
);

pub const SHAPE_VERT: ZslShader = zsl_shader!(
    push Pc { viewport: f32x2 }
    vertex shape_vs(
        @location(0) rect: f32x4,
        @location(1) color: f32x4,
        @location(2) shape: f32x4,
        vi: vertex_index,
        pc: Pc,
    ) -> (f32x4, f32x2, f32x4, f32x2, f32x3, f32x2) {
        let corner = f32x2(f32((26 >> vi) & 1), f32((52 >> vi) & 1)) * 2.0 - 1.0
        let half_size = rect.zw * 0.5
        let local = corner * (half_size + (shape.y * 0.5 + 1.0 + shape.z * 3.0))
        let px = rect.xy + half_size + local
        (f32x4((px / pc.viewport * 2.0 - 1.0) * f32x2(1.0, -1.0), 0.0, 1.0), local, color, half_size, shape.xyz, px)
    }
);

pub const SHAPE_FRAG: ZslShader = zsl_shader!(
    push Pc { viewport: f32x2, mask_origin: f32x2, mask_size: f32x2, mask_on: u32, linear: u32, mask_slot: u32, slot: u32 }
    fragment shape_fs(
        @location(0) local: f32x2,
        @location(1) color: f32x4,
        @location(2) half_size: f32x2,
        @location(3) shape: f32x3,
        @location(4) px: f32x2,
        tex: textures, pc: Pc,
    ) -> f32x4 {
        let clip_cov = 1.0
        if pc.mask_on != 0 {
            clip_cov = tex[pc.mask_slot].sample_level((px - pc.mask_origin) / pc.mask_size, 0.0).a
        }
        if clip_cov <= 0.0 { discard }
        let r = clamp(shape.x, 0.0, min(half_size.x, half_size.y))
        let q = abs(local) - half_size + r
        let d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r
        if shape.y > 0.0 {
            d = abs(d) - shape.y * 0.5
        }
        let alpha = clamp(0.5 - d, 0.0, 1.0)
        // rounded: the exact area under the edge's tangent line, as the CPU's circle
        if shape.x > 0.0 {
            let m = max(q, f32x2(0.0, 0.0))
            let len = length(m)
            let n = f32x2(1.0, 0.0)
            if q.y > q.x {
                n = f32x2(0.0, 1.0)
            }
            if len > 0.0001 {
                n = m / len
            }
            let na = max(n.x, n.y)
            let nb = max(min(n.x, n.y), 0.000001)
            let reach = (na + nb) * 0.5
            let flat = (na - nb) * 0.5
            let base = len + min(max(q.x, q.y), 0.0) - r
            let half = shape.y * 0.5
            // inside the outer edge by u, and inside the inner one (strokes) by v
            let u = half - base
            let au = clamp(0.5 + u / na, 0.0, 1.0)
            if abs(u) > flat {
                let c = max(reach - abs(u), 0.0)
                au = c * c / (2.0 * na * nb)
                if u > 0.0 {
                    au = 1.0 - au
                }
            }
            alpha = au
            if shape.y > 0.0 {
                let v = -half - base
                let av = clamp(0.5 + v / na, 0.0, 1.0)
                if abs(v) > flat {
                    let c = max(reach - abs(v), 0.0)
                    av = c * c / (2.0 * na * nb)
                    if v > 0.0 {
                        av = 1.0 - av
                    }
                }
                alpha = au - av
            }
        }
        // square corners: the exact area the box covers, as the CPU, not distance to the corner
        if shape.x <= 0.0 {
            let a = abs(local)
            let ho = half_size + shape.y * 0.5
            let o = clamp(min(ho, a + 0.5) - max(-ho, a - 0.5), 0.0, 1.0)
            alpha = o.x * o.y
            if shape.y > 0.0 {
                let hi = max(half_size - shape.y * 0.5, 0.0)
                let i = clamp(min(hi, a + 0.5) - max(-hi, a - 0.5), 0.0, 1.0)
                alpha = alpha - i.x * i.y
            }
        }
        if shape.z > 0.0 {
            let x = abs(d) / (shape.z * 1.41421356)
            let t = 1.0 / (1.0 + 0.3275911 * x)
            let tail = 0.5 * t * (0.254829592 + t * (-0.284496736 + t * (1.421413741 + t * (-1.453152027 + t * 1.061405429)))) * exp(-x * x)
            alpha = tail
            if d < 0.0 {
                alpha = 1.0 - tail
            }
        }
        if alpha <= 0.0 {
            discard
        }
        let rgb = color.rgb
        if pc.linear != 0 {
            rgb = mix(rgb / 12.92, pow((rgb + 0.055) / 1.055, f32x3(2.4, 2.4, 2.4)), step(f32x3(0.04045, 0.04045, 0.04045), rgb))
        }
        f32x4(rgb, color.a * alpha * clip_cov)
    }
);

pub const GRADIENT_VERT: ZslShader = zsl_shader!(
    push Pc { viewport: f32x2 }
    vertex gradient_vs(
        @location(0) rect: f32x4,
        @location(1) across: f32x4,
        @location(2) down: f32x4,
        @location(3) args: f32x4,
        @location(4) uv: f32x4,
        vi: vertex_index,
        pc: Pc,
    ) -> (f32x4, f32x2, f32x4, f32x4, f32x4, f32x2) {
        let corner = f32x2(f32((26 >> vi) & 1), f32((52 >> vi) & 1))
        let px = rect.xy + corner * rect.zw
        (f32x4((px / pc.viewport * 2.0 - 1.0) * f32x2(1.0, -1.0), 0.0, 1.0), px, across, down, args, mix(uv.xy, uv.zw, corner))
    }
);

/// The offset at a pixel as the CPU's `Shade` finds it, then its colour in the table.
pub const GRADIENT_FRAG: ZslShader = zsl_shader!(
    push Pc { viewport: f32x2, mask_origin: f32x2, mask_size: f32x2, mask_on: u32, linear: u32, mask_slot: u32, slot: u32, cover: u32 }
    fragment gradient_fs(
        @location(0) px: f32x2,
        @location(1) across: f32x4,
        @location(2) down: f32x4,
        @location(3) args: f32x4,
        @location(4) uv: f32x2,
        tex: textures,
        pc: Pc,
    ) -> f32x4 {
        let alpha = down.w
        if pc.mask_on != 0 {
            alpha = alpha * tex[pc.mask_slot].sample_level((px - pc.mask_origin) / pc.mask_size, 0.0).a
        }
        let code = u32(across.w + 0.5)
        if code >= 32 {
            alpha = alpha * tex[pc.cover].sample_level(uv, 0.0).r
        }
        if alpha <= 0.0 { discard }
        let q = f32x2(dot(across.xy, px) + across.z, dot(down.xy, px) + down.z)
        let kind = code & 3
        let t = q.x
        if kind == 1 {
            t = length(q) * args.x + args.y
        }
        if kind == 2 {
            let turn = atan2(q.y, q.x) / 6.28318531
            if turn < 0.0 { turn = turn + 1.0 }
            t = turn * args.x
        }
        if kind == 3 {
            let a = dot(args.xy, args.xy) - args.w * args.w
            let b = dot(q, args.xy) + args.z * args.w
            let c = dot(q, q) - args.z * args.z
            let under = b * b - a * c
            if under < 0.0 { discard }
            let root = sqrt(under)
            if b < 0.0 { root = -root }
            let sum = b + root
            let one = 0.0
            if sum != 0.0 { one = c / sum }
            let other = one
            if abs(a) > 0.000001 { other = sum / a }
            t = max(one, other)
            if args.z + args.w * t < 0.0 {
                t = min(one, other)
                if args.z + args.w * t < 0.0 { discard }
            }
        }
        let spread = (code >> 2) & 3
        if spread == 0 {
            t = clamp(t, 0.0, 1.0)
        }
        if spread == 1 {
            t = t - floor(t)
        }
        if spread == 2 {
            let turned = t * 0.5
            t = 1.0 - abs(2.0 * (turned - floor(turned)) - 1.0)
        }
        let steps = 256.0
        if ((code >> 4) & 1) == 1 { steps = 1024.0 }
        let color = tex[pc.slot].sample_level(f32x2((floor(t * (steps - 1.0) + 0.5) + 0.5) / steps, 0.5), 0.0)
        let rgb = color.rgb
        if pc.linear != 0 {
            rgb = mix(rgb / 12.92, pow((rgb + 0.055) / 1.055, f32x3(2.4, 2.4, 2.4)), step(f32x3(0.04045, 0.04045, 0.04045), rgb))
        }
        f32x4(rgb, color.a * alpha)
    }
);

pub const IMAGE_VERT: ZslShader = zsl_shader!(
    push Pc { viewport: f32x2 }
    vertex image_vs(
        @location(0) rect: f32x4,
        @location(1) uv: f32x4,
        @location(2) tint: f32x4,
        @location(3) sampling: f32x4,
        @location(4) affine: f32x4,
        vi: vertex_index,
        pc: Pc,
    ) -> (f32x4, f32x2, f32x4, f32x4, f32x2, f32, f32x4) {
        let corner = f32x2(f32((26 >> vi) & 1), f32((52 >> vi) & 1))
        let px = rect.xy + corner * rect.zw + f32x2(corner.y * affine.y, corner.x * affine.x)
        (f32x4((px / pc.viewport * 2.0 - 1.0) * f32x2(1.0, -1.0), 0.0, 1.0), mix(uv.xy, uv.zw, corner), tint, sampling, px, affine.z, uv)
    }
);

pub const IMAGE_FRAG: ZslShader = zsl_shader!(
    push Pc { viewport: f32x2, mask_origin: f32x2, mask_size: f32x2, mask_on: u32, linear: u32, mask_slot: u32, slot: u32 }
    fragment image_fs(
        @location(0) uv: f32x2,
        @location(1) tint: f32x4,
        @location(2) sampling: f32x4,
        @location(3) px: f32x2,
        @location(4) decoded: f32,
        @location(5) region: f32x4,
        tex: textures,
        pc: Pc,
    ) -> f32x4 {
        let clip_cov = 1.0
        if pc.mask_on != 0 {
            clip_cov = tex[pc.mask_slot].sample_level((px - pc.mask_origin) / pc.mask_size, 0.0).a
        }
        if clip_cov <= 0.0 { discard }
        // Taps stay in the source rect's texels and mix premultiplied, as the CPU.
        let size = sampling.xy
        let lo = floor(min(region.xy, region.zw) * size + 0.001)
        let hi = max(ceil(max(region.xy, region.zw) * size - 0.001) - 1.0, lo)
        let color = f32x4(0.0, 0.0, 0.0, 0.0)
        if sampling.w > 0.5 {
            color = tex[pc.slot].sample(uv)
        } else {
            if sampling.z > 0.5 {
                color = tex[pc.slot].sample_level((clamp(floor(uv * size), lo, hi) + 0.5) / size, 0.0)
            } else {
                let p = uv * size - 0.5
                let f = floor(p)
                let t = p - f
                let a = (clamp(f, lo, hi) + 0.5) / size
                let b = (clamp(f + 1.0, lo, hi) + 0.5) / size
                let c00 = tex[pc.slot].sample_level(a, 0.0)
                let c10 = tex[pc.slot].sample_level(f32x2(b.x, a.y), 0.0)
                let c01 = tex[pc.slot].sample_level(f32x2(a.x, b.y), 0.0)
                let c11 = tex[pc.slot].sample_level(b, 0.0)
                let top = mix(f32x4(c00.rgb * c00.a, c00.a), f32x4(c10.rgb * c10.a, c10.a), t.x)
                let bottom = mix(f32x4(c01.rgb * c01.a, c01.a), f32x4(c11.rgb * c11.a, c11.a), t.x)
                let m = mix(top, bottom, t.y)
                color = f32x4(m.rgb / max(m.a, 0.000001), m.a)
            }
        }
        let painted = color * tint
        let rgb = painted.rgb
        if pc.linear != 0 && decoded < 0.5 {
            rgb = mix(rgb / 12.92, pow((rgb + 0.055) / 1.055, f32x3(2.4, 2.4, 2.4)), step(f32x3(0.04045, 0.04045, 0.04045), rgb))
        }
        f32x4(rgb, painted.a * clip_cov)
    }
);

/// [`IMAGE_VERT`] for an instance with an array layer, which it hands on.
pub const IMAGE_ARRAY_VERT: ZslShader = zsl_shader!(
    push Pc { viewport: f32x2 }
    vertex image_array_vs(
        @location(0) rect: f32x4,
        @location(1) uv: f32x4,
        @location(2) tint: f32x4,
        @location(3) sampling: f32x4,
        @location(4) affine: f32x4,
        @location(5) layer: f32,
        vi: vertex_index,
        pc: Pc,
    ) -> (f32x4, f32x2, f32x4, f32x4, f32x2, f32, f32x4, f32) {
        let corner = f32x2(f32((26 >> vi) & 1), f32((52 >> vi) & 1))
        let px = rect.xy + corner * rect.zw + f32x2(corner.y * affine.y, corner.x * affine.x)
        (f32x4((px / pc.viewport * 2.0 - 1.0) * f32x2(1.0, -1.0), 0.0, 1.0), mix(uv.xy, uv.zw, corner), tint, sampling, px, affine.z, uv, layer)
    }
);

/// [`IMAGE_FRAG`] sampling a layer of the array texture at `pc.slot` in the array table.
pub const IMAGE_ARRAY_FRAG: ZslShader = zsl_shader!(
    push Pc { viewport: f32x2, mask_origin: f32x2, mask_size: f32x2, mask_on: u32, linear: u32, mask_slot: u32, slot: u32 }
    fragment image_array_fs(
        @location(0) uv: f32x2,
        @location(1) tint: f32x4,
        @location(2) sampling: f32x4,
        @location(3) px: f32x2,
        @location(4) decoded: f32,
        @location(5) region: f32x4,
        @location(6) layer: f32,
        tex: textures,
        arr: texture_arrays,
        pc: Pc,
    ) -> f32x4 {
        let clip_cov = 1.0
        if pc.mask_on != 0 {
            clip_cov = tex[pc.mask_slot].sample_level((px - pc.mask_origin) / pc.mask_size, 0.0).a
        }
        if clip_cov <= 0.0 { discard }
        // Taps stay in the source rect's texels and mix premultiplied, as the CPU.
        let size = sampling.xy
        let lo = floor(min(region.xy, region.zw) * size + 0.001)
        let hi = max(ceil(max(region.xy, region.zw) * size - 0.001) - 1.0, lo)
        let color = f32x4(0.0, 0.0, 0.0, 0.0)
        if sampling.w > 0.5 {
            color = arr[pc.slot].sample(uv, layer)
        } else {
            if sampling.z > 0.5 {
                color = arr[pc.slot].sample_level((clamp(floor(uv * size), lo, hi) + 0.5) / size, layer, 0.0)
            } else {
                let p = uv * size - 0.5
                let f = floor(p)
                let t = p - f
                let a = (clamp(f, lo, hi) + 0.5) / size
                let b = (clamp(f + 1.0, lo, hi) + 0.5) / size
                let c00 = arr[pc.slot].sample_level(a, layer, 0.0)
                let c10 = arr[pc.slot].sample_level(f32x2(b.x, a.y), layer, 0.0)
                let c01 = arr[pc.slot].sample_level(f32x2(a.x, b.y), layer, 0.0)
                let c11 = arr[pc.slot].sample_level(b, layer, 0.0)
                let top = mix(f32x4(c00.rgb * c00.a, c00.a), f32x4(c10.rgb * c10.a, c10.a), t.x)
                let bottom = mix(f32x4(c01.rgb * c01.a, c01.a), f32x4(c11.rgb * c11.a, c11.a), t.x)
                let m = mix(top, bottom, t.y)
                color = f32x4(m.rgb / max(m.a, 0.000001), m.a)
            }
        }
        let painted = color * tint
        let rgb = painted.rgb
        if pc.linear != 0 && decoded < 0.5 {
            rgb = mix(rgb / 12.92, pow((rgb + 0.055) / 1.055, f32x3(2.4, 2.4, 2.4)), step(f32x3(0.04045, 0.04045, 0.04045), rgb))
        }
        f32x4(rgb, painted.a * clip_cov)
    }
);

/// Draws a YUV picture: Y at `pc.slot`, and U and V in the texture at `pc.chroma`, or when that is
/// the same one, side by side under Y. `sampling.zw` are the texels a pixel covers. Its samples are
/// averaged when more than one, up to eight a side. The factors are those of `YuvWeights`. With
/// `hdr` 1 (PQ) and 2 (HLG) the light is brought to that of a usual screen, as `aurea_video` does.
pub const IMAGE_YUV_FRAG: ZslShader = zsl_shader!(
    push Pc { viewport: f32x2, mask_origin: f32x2, mask_size: f32x2, mask_on: u32, linear: u32, black: f32, luma: f32, red_v: f32, green_u: f32, green_v: f32, blue_u: f32, grey: f32, hdr: u32, mask_slot: u32, slot: u32, chroma: u32 }
    fragment image_yuv_fs(
        @location(0) uv: f32x2,
        @location(1) tint: f32x4,
        @location(2) sampling: f32x4,
        @location(3) px: f32x2,
        @location(4) decoded: f32,
        @location(5) region: f32x4,
        tex: textures,
        pc: Pc,
    ) -> f32x4 {
        let clip_cov = 1.0
        if pc.mask_on != 0 {
            clip_cov = tex[pc.mask_slot].sample_level((px - pc.mask_origin) / pc.mask_size, 0.0).a
        }
        if clip_cov <= 0.0 { discard }
        let size = sampling.xy
        let chroma = ceil(size * 0.5)
        let whole = size
        if pc.chroma == pc.slot { whole = f32x2(chroma.x * 2.0, size.y + chroma.y) }
        let taps = clamp(ceil(sampling.zw - 0.01), 1.0, 8.0)
        let across = u32(taps.x)
        let down = u32(taps.y)
        let y = 0.0
        let u = 0.0
        let v = 0.0
        for j in 0..down {
            for i in 0..across {
                let off = (f32x2(f32(i), f32(j)) + 0.5) / taps - 0.5
                let p = clamp(uv * size + off * sampling.zw, f32x2(0.5, 0.5), size - 0.5)
                let c = clamp(p * 0.5, f32x2(0.5, 0.5), chroma - 0.5)
                y = y + tex[pc.slot].sample_level(p / whole, 0.0).r
                if pc.chroma != pc.slot {
                    let pair = tex[pc.chroma].sample_level(c / chroma, 0.0)
                    u = u + pair.r
                    v = v + pair.g
                } else {
                    u = u + tex[pc.slot].sample_level((c + f32x2(0.0, size.y)) / whole, 0.0).r
                    v = v + tex[pc.slot].sample_level((c + f32x2(chroma.x, size.y)) / whole, 0.0).r
                }
            }
        }
        let count = taps.x * taps.y
        let luma = (y / count - pc.black) * pc.luma
        let cb = u / count - pc.grey
        let cr = v / count - pc.grey
        let color = f32x3(luma + pc.red_v * cr, luma - pc.green_u * cb - pc.green_v * cr, luma + pc.blue_u * cb)
        let shown = clamp(color, f32x3(0.0, 0.0, 0.0), f32x3(1.0, 1.0, 1.0))
        if pc.hdr != 0 {
            // light, where 1 is 1000 nits
            let light = f32x3(0.0, 0.0, 0.0)
            if pc.hdr == 1 {
                let root = pow(shown, f32x3(0.012683313, 0.012683313, 0.012683313))
                light = 10.0 * pow(max(root - 0.8359375, f32x3(0.0, 0.0, 0.0)) / (18.851563 - 18.6875 * root), f32x3(6.277395, 6.277395, 6.277395))
            } else {
                let high = (exp((shown - 0.5599107) / 0.17883277) + 0.28466892) / 12.0
                light = mix(shown * shown / 3.0, high, step(f32x3(0.5, 0.5, 0.5), shown))
                light = light * pow(max(dot(light, f32x3(0.2627, 0.678, 0.0593)), 0.000001), 0.2)
            }
            // the brightest of three brought up to white of 203 nits (BT.2390)
            let most = max(max(max(light.r, light.g), light.b), 0.000001)
            let root = pow(most * 0.1, 0.15930176)
            let signal = pow((0.8359375 + 18.851563 * root) / (1.0 + 18.6875 * root), 78.84375) / 0.7518271
            let to = most
            if signal > 0.65855 {
                let t = min((signal - 0.65855) / 0.34145, 1.0)
                let bent = (2.0 * t * t * t - 3.0 * t * t + 1.0) * 0.65855 + (t * t * t - 2.0 * t * t + t) * 0.34145 + (3.0 * t * t - 2.0 * t * t * t) * 0.7723667
                let back = pow(bent * 0.7518271, 0.012683313)
                to = min(10.0 * pow(max(back - 0.8359375, 0.0) / (18.851563 - 18.6875 * back), 6.277395), 0.203)
            }
            let wide = light * (to / most / 0.203)
            // BT.2020 to BT.709
            let narrow = clamp(f32x3(dot(wide, f32x3(1.6605, 0.0 - 0.5876, 0.0 - 0.0728)), dot(wide, f32x3(0.0 - 0.1246, 1.1329, 0.0 - 0.0083)), dot(wide, f32x3(0.0 - 0.0182, 0.0 - 0.1006, 1.1187))), f32x3(0.0, 0.0, 0.0), f32x3(1.0, 1.0, 1.0))
            shown = mix(narrow * 12.92, 1.055 * pow(narrow, f32x3(0.41666666, 0.41666666, 0.41666666)) - 0.055, step(f32x3(0.0031308, 0.0031308, 0.0031308), narrow))
        }
        let rgb = shown * tint.rgb
        if pc.linear != 0 {
            rgb = mix(rgb / 12.92, pow((rgb + 0.055) / 1.055, f32x3(2.4, 2.4, 2.4)), step(f32x3(0.04045, 0.04045, 0.04045), rgb))
        }
        f32x4(rgb, tint.a * clip_cov)
    }
);

pub const TEXT_VERT: ZslShader = zsl_shader!(
    push Pc { viewport: f32x2 }
    vertex text_vs(
        @location(0) rect: f32x4,
        @location(1) color: f32x4,
        @location(2) uv: f32x4,
        @location(3) mono: f32,
        vi: vertex_index,
        pc: Pc,
    ) -> (f32x4, f32x2, f32x4, f32x2, f32) {
        let corner = f32x2(f32((26 >> vi) & 1), f32((52 >> vi) & 1))
        let px = rect.xy + corner * rect.zw
        (f32x4((px / pc.viewport * 2.0 - 1.0) * f32x2(1.0, -1.0), 0.0, 1.0), mix(uv.xy, uv.zw, corner), color, px, mono)
    }
);

pub const TEXT_FRAG: ZslShader = zsl_shader!(
    push Pc { viewport: f32x2, mask_origin: f32x2, mask_size: f32x2, mask_on: u32, linear: u32, mask_slot: u32, slot: u32 }
    fragment text_fs(@location(0) uv: f32x2, @location(1) color: f32x4, @location(2) px: f32x2, @location(3) mono: f32, tex: textures, pc: Pc) -> f32x4 {
        let clip_cov = 1.0
        if pc.mask_on != 0 {
            clip_cov = tex[pc.mask_slot].sample_level((px - pc.mask_origin) / pc.mask_size, 0.0).a
        }
        if clip_cov <= 0.0 { discard }
        let mask = tex[pc.slot].sample(uv)
        let cover = mask.a
        if mono > 0.5 { cover = mask.r }
        let alpha = cover * color.a * clip_cov
        if alpha <= 0.0 {
            discard
        }
        let rgb = color.rgb
        if pc.linear != 0 {
            rgb = mix(rgb / 12.92, pow((rgb + 0.055) / 1.055, f32x3(2.4, 2.4, 2.4)), step(f32x3(0.04045, 0.04045, 0.04045), rgb))
        }
        f32x4(rgb, alpha)
    }
);

pub const TEXT_DUAL_SOURCE_FRAG: ZslShader = zsl_shader!(
    push Pc { viewport: f32x2, mask_origin: f32x2, mask_size: f32x2, mask_on: u32, linear: u32, mask_slot: u32, slot: u32 }
    fragment text_lcd_fs(@location(0) uv: f32x2, @location(1) color: f32x4, @location(2) px: f32x2, @location(3) mono: f32, tex: textures, pc: Pc)
        -> (@location(0) @blend_src(0) f32x4, @location(0) @blend_src(1) f32x4)
    {
        let clip_cov = 1.0
        if pc.mask_on != 0 {
            clip_cov = tex[pc.mask_slot].sample_level((px - pc.mask_origin) / pc.mask_size, 0.0).a
        }
        if clip_cov <= 0.0 { discard }
        let mask = tex[pc.slot].sample(uv)
        let lit = mask.rgb
        if mono > 0.5 { lit = f32x3(mask.r, mask.r, mask.r) }
        let coverage = lit * color.a * clip_cov
        let alpha = max(coverage.r, max(coverage.g, coverage.b))
        if alpha <= 0.0 {
            discard
        }
        let rgb = color.rgb
        if pc.linear != 0 {
            rgb = mix(rgb / 12.92, pow((rgb + 0.055) / 1.055, f32x3(2.4, 2.4, 2.4)), step(f32x3(0.04045, 0.04045, 0.04045), rgb))
        }
        (f32x4(rgb, 1.0), f32x4(coverage, alpha))
    }
);

/// A quad over the whole target. The viewport and scissor pick the part drawn.
pub const BOX_VERT: ZslShader = zsl_shader!(
    vertex box_vs(vi: vertex_index) -> f32x4 {
        let corner = f32x2(f32((26 >> vi) & 1), f32((52 >> vi) & 1))
        f32x4(corner * 2.0 - 1.0, 0.0, 1.0)
    }
);

/// One box pass of a backdrop blur, as the CPU runs it: each texel the average of `2 * half + 1`
/// along x or y, reads held to the region (edges repeat). Source and target share pixel
/// coordinates. With `colour` set the result also goes through the backdrop's colour matrix. With
/// `srgb` set the textures are sRGB, so taps are encoded first and the result decoded: the blur
/// mixes stored values, as the CPU does.
pub const BOX_FRAG: ZslShader = zsl_shader!(
    push P {
        size_x: f32, size_y: f32, x0: f32, y0: f32, x1: f32, y1: f32, dir_x: f32, dir_y: f32,
        span: u32, colour: u32,
        r0: f32, r1: f32, r2: f32, r3: f32,
        g0: f32, g1: f32, g2: f32, g3: f32,
        b0: f32, b1: f32, b2: f32, b3: f32,
        srgb: u32,
        slot: u32
    }
    fragment box_fs(pos: frag_coord, tex: textures, p: P) -> f32x4 {
        let ax = floor(pos.x)
        let ay = floor(pos.y)
        let sum = f32x4(0.0, 0.0, 0.0, 0.0)
        let taps = p.span * 2 + 1
        for i in 0..taps {
            let k = f32(i) - f32(p.span)
            let sx = min(max(ax + p.dir_x * k, p.x0), p.x1 - 1.0)
            let sy = min(max(ay + p.dir_y * k, p.y0), p.y1 - 1.0)
            let tap = tex[p.slot].sample_level(f32x2((sx + 0.5) / p.size_x, (sy + 0.5) / p.size_y), 0.0)
            if p.srgb != 0 {
                let e = tap.rgb / max(tap.a, 0.000001)
                tap = f32x4(mix(e * 12.92, pow(e, f32x3(0.41666667, 0.41666667, 0.41666667)) * 1.055 - 0.055, step(f32x3(0.0031308, 0.0031308, 0.0031308), e)) * tap.a, tap.a)
            }
            sum = sum + tap
        }
        let c = sum / f32(taps)
        if p.colour != 0 {
            let s = c.rgb / max(c.a, 0.000001)
            let r = p.r0 * s.r + p.r1 * s.g + p.r2 * s.b + p.r3
            let g = p.g0 * s.r + p.g1 * s.g + p.g2 * s.b + p.g3
            let b = p.b0 * s.r + p.b1 * s.g + p.b2 * s.b + p.b3
            c = f32x4(clamp(f32x3(r, g, b), f32x3(0.0, 0.0, 0.0), f32x3(1.0, 1.0, 1.0)) * c.a, c.a)
        }
        if p.srgb != 0 {
            let e = c.rgb / max(c.a, 0.000001)
            c = f32x4(mix(e / 12.92, pow((e + 0.055) / 1.055, f32x3(2.4, 2.4, 2.4)), step(f32x3(0.04045, 0.04045, 0.04045), e)) * c.a, c.a)
        }
        c
    }
);

/// A backdrop's result, which replaces what is under it as far as the clip covers: its colour and
/// alpha as they are (premultiplied), and the cover as the second source.
pub const BACKDROP_REPLACE_FRAG: ZslShader = zsl_shader!(
    push Pc { viewport: f32x2, mask_origin: f32x2, mask_size: f32x2, mask_on: u32, linear: u32, mask_slot: u32, slot: u32 }
    fragment backdrop_replace_fs(@location(2) sampling: f32x4, @location(3) px: f32x2, tex: textures, pc: Pc)
        -> (@location(0) @blend_src(0) f32x4, @location(0) @blend_src(1) f32x4)
    {
        let cover = 1.0
        if pc.mask_on != 0 {
            cover = tex[pc.mask_slot].sample_level((px - pc.mask_origin) / pc.mask_size, 0.0).a
        }
        if cover <= 0.0 { discard }
        let color = tex[pc.slot].sample_level((floor(px) + 0.5) / sampling.xy, 0.0)
        (color, f32x4(cover, cover, cover, cover))
    }
);

/// As [`BACKDROP_REPLACE_FRAG`] with one source: it blends over, the same on an opaque frame.
pub const BACKDROP_FRAG: ZslShader = zsl_shader!(
    push Pc { viewport: f32x2, mask_origin: f32x2, mask_size: f32x2, mask_on: u32, linear: u32, mask_slot: u32, slot: u32 }
    fragment backdrop_fs(@location(2) sampling: f32x4, @location(3) px: f32x2, tex: textures, pc: Pc) -> f32x4 {
        let cover = 1.0
        if pc.mask_on != 0 {
            cover = tex[pc.mask_slot].sample_level((px - pc.mask_origin) / pc.mask_size, 0.0).a
        }
        if cover <= 0.0 { discard }
        let color = tex[pc.slot].sample_level((floor(px) + 0.5) / sampling.xy, 0.0)
        f32x4(color.rgb / max(color.a, 0.000001), color.a * cover)
    }
);

/// An item drawn alone into `layer` (premultiplied), blended onto `under`, a copy of what it
/// covers, with `mode`, as the CPU does: on stored sRGB values, the mode's result weighted by how
/// much source and destination overlap. `mode` counts the blend modes after normal, from 1.
pub const COMPOSITE_FRAG: ZslShader = zsl_shader!(
    push P { size_x: f32, size_y: f32, mode: u32, srgb: u32, layer: u32, under: u32 }
    fragment composite_fs(pos: frag_coord, tex: textures, p: P) -> f32x4 {
        let uv = f32x2(pos.x / p.size_x, pos.y / p.size_y)
        let top = tex[p.layer].sample_level(uv, 0.0)
        if top.a <= 0.0 { discard }
        let base = tex[p.under].sample_level(uv, 0.0)
        let s = clamp(top.rgb / top.a, f32x3(0.0, 0.0, 0.0), f32x3(1.0, 1.0, 1.0))
        let d = clamp(base.rgb / max(base.a, 0.000001), f32x3(0.0, 0.0, 0.0), f32x3(1.0, 1.0, 1.0))
        if p.srgb != 0 {
            s = mix(s * 12.92, pow(s, f32x3(0.41666667, 0.41666667, 0.41666667)) * 1.055 - 0.055, step(f32x3(0.0031308, 0.0031308, 0.0031308), s))
            d = mix(d * 12.92, pow(d, f32x3(0.41666667, 0.41666667, 0.41666667)) * 1.055 - 0.055, step(f32x3(0.0031308, 0.0031308, 0.0031308), d))
        }
        let one = f32x3(1.0, 1.0, 1.0)
        let half = f32x3(0.5, 0.5, 0.5)
        let tiny = f32x3(0.000001, 0.000001, 0.000001)
        let b = s * d
        if p.mode == 2 { b = one - (one - s) * (one - d) }
        if p.mode == 3 { b = mix(one - 2.0 * (one - s) * (one - d), 2.0 * s * d, one - step(half, d)) }
        if p.mode == 4 { b = min(s, d) }
        if p.mode == 5 { b = max(s, d) }
        if p.mode == 6 { b = min(one, d / max(one - s, tiny)) }
        if p.mode == 7 { b = one - min(one, (one - d) / max(s, tiny)) }
        if p.mode == 8 { b = mix(one - 2.0 * (one - s) * (one - d), 2.0 * s * d, one - step(half, s)) }
        if p.mode == 9 {
            let lo = d * (one - (one - 2.0 * s) * (one - d))
            let near = ((16.0 * d - 12.0) * d + 4.0) * d
            let far = sqrt(d) - d
            let g = mix(far, near, step(d, f32x3(0.25, 0.25, 0.25)))
            let hi = d * (one + (2.0 * s - one) * g)
            b = mix(hi, lo, step(s, half))
        }
        if p.mode == 10 { b = abs(s - d) }
        if p.mode == 11 { b = s + d - 2.0 * s * d }
        let sa = top.a
        let da = base.a
        let both = sa * da
        let only_s = sa * (1.0 - da)
        let only_d = da * (1.0 - sa)
        let total = both + only_s + only_d
        let c = (s * only_s + d * only_d + b * both) / total
        if p.srgb != 0 {
            c = mix(c / 12.92, pow((c + 0.055) / 1.055, f32x3(2.4, 2.4, 2.4)), step(f32x3(0.04045, 0.04045, 0.04045), c))
        }
        f32x4(c * total, total)
    }
);

/// One texel of the next mip level. Span weights and alpha-weighted sums run in the same order
/// as `area_downsample`, so the rounding matches the CPU result. `src` is the level above `dst`.
pub const MIP_DOWN: ZslShader = zsl_shader!(
    push P { rx: f32, ry: f32 }
    @workgroup_size(8, 8)
    kernel mip_down(src: image, dst: image, p: P, id: global_id) {
        let x = id.x
        let y = id.y
        if x < dst.width() && y < dst.height() {
            let rx = p.rx
            let ry = p.ry
            let lox = f32(x) * rx
            let hix = f32(x + 1) * rx
            let loy = f32(y) * ry
            let hiy = f32(y + 1) * ry
            let x0 = u32(floor(lox))
            let x1 = min(u32(ceil(hix)), src.width())
            let y0 = u32(floor(loy))
            let y1 = min(u32(ceil(hiy)), src.height())
            let s0 = 0.0
            let s1 = 0.0
            let s2 = 0.0
            let s3 = 0.0
            for ty in y0..y1 {
                // Divisions are corrected by a fused residual: a plain GPU `/` can be an ulp off
                // from IEEE, which moves a value across a rounding tie against the CPU.
                let wyn = max(min(hiy, f32(ty + 1)) - max(loy, f32(ty)), 0.0)
                let wyq = wyn / ry
                let wy = wyq + mul_add_f32(0.0 - wyq, ry, wyn) / ry
                for tx in x0..x1 {
                    let wxn = max(min(hix, f32(tx + 1)) - max(lox, f32(tx)), 0.0)
                    let wxq = wxn / rx
                    let wx = wxq + mul_add_f32(0.0 - wxq, rx, wxn) / rx
                    let pa = floor(src.load(tx, ty).a * 255.0 + 0.5)
                    let pr = floor(src.load(tx, ty).r * 255.0 + 0.5)
                    let pg = floor(src.load(tx, ty).g * 255.0 + 0.5)
                    let pb = floor(src.load(tx, ty).b * 255.0 + 0.5)
                    let a = pa * wx * wy
                    s0 = s0 + pr * a
                    s1 = s1 + pg * a
                    s2 = s2 + pb * a
                    s3 = s3 + a
                }
            }
            let r = 0.0
            let g = 0.0
            let b = 0.0
            if s3 > 0.0 {
                let qr0 = s0 / s3
                let qr = qr0 + mul_add_f32(0.0 - qr0, s3, s0) / s3
                let qg0 = s1 / s3
                let qg = qg0 + mul_add_f32(0.0 - qg0, s3, s1) / s3
                let qb0 = s2 / s3
                let qb = qb0 + mul_add_f32(0.0 - qb0, s3, s2) / s3
                let fr = floor(qr)
                let fg = floor(qg)
                let fb = floor(qb)
                r = fr
                g = fg
                b = fb
                if qr - fr >= 0.5 {
                    r = fr + 1.0
                }
                if qg - fg >= 0.5 {
                    g = fg + 1.0
                }
                if qb - fb >= 0.5 {
                    b = fb + 1.0
                }
            }
            let fa = floor(s3)
            let oa = fa
            if s3 - fa >= 0.5 {
                oa = fa + 1.0
            }
            dst.store(x, y, min(r, 255.0) / 255.0, min(g, 255.0) / 255.0, min(b, 255.0) / 255.0, min(oa, 255.0) / 255.0)
        }
    }
);

#[cfg(test)]
mod tests {
    use std::env::temp_dir;
    use std::fs::{remove_file, write};
    use std::mem::size_of_val;
    use std::process::{Command, id};
    use std::slice::from_raw_parts;

    use super::*;

    const SHADERS: [(&str, &ZslShader); 19] = [
        ("clip_mask", &CLIP_MASK),
        ("rect.vert", &RECT_VERT),
        ("rect.frag", &RECT_FRAG),
        ("shape.vert", &SHAPE_VERT),
        ("shape.frag", &SHAPE_FRAG),
        ("gradient.vert", &GRADIENT_VERT),
        ("gradient.frag", &GRADIENT_FRAG),
        ("image.vert", &IMAGE_VERT),
        ("image.frag", &IMAGE_FRAG),
        ("image_array.vert", &IMAGE_ARRAY_VERT),
        ("image_array.frag", &IMAGE_ARRAY_FRAG),
        ("image_yuv.frag", &IMAGE_YUV_FRAG),
        ("text.vert", &TEXT_VERT),
        ("text.frag", &TEXT_FRAG),
        ("text_lcd.frag", &TEXT_DUAL_SOURCE_FRAG),
        ("box.vert", &BOX_VERT),
        ("box.frag", &BOX_FRAG),
        ("composite.frag", &COMPOSITE_FRAG),
        ("mip_down", &MIP_DOWN),
    ];

    #[test]
    fn shaders_validate() {
        for (name, shader) in SHADERS {
            let path = temp_dir().join(format!("aurea_{}_{name}.spv", id()));
            let spv = shader.spv.unwrap_or_else(|e| panic!("{name}: {e}"));
            // SAFETY: SPIR-V words viewed as their bytes.
            let bytes = unsafe { from_raw_parts(spv.as_ptr().cast::<u8>(), size_of_val(spv)) };
            write(&path, bytes).expect("write spv");
            let out = Command::new("spirv-val")
                .args(["--target-env", "vulkan1.2"])
                .arg(&path)
                .output();
            let _ = remove_file(&path);
            let Ok(out) = out else {
                return;
            };
            assert!(
                out.status.success(),
                "{name}: {}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}
