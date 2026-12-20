struct Scene {
    extent: vec4f,       // logical width, height, radius, reveal
    body: vec4f,         // x, y, width, height
    material: vec4f,     // tint alpha, bevel, rim width, contrast
    pointer: vec4f,      // x, y, light intensity, press intensity
    optics: vec4f,       // displacement, dispersion, blur mip, opaque scene
    style: vec4f,        // dark palette weight, notch flag, black palette weight, unbacked overview flag
}
@group(0) @binding(0) var<uniform> scene: Scene;
@group(0) @binding(1) var linear_sampler: sampler;
@group(0) @binding(2) var compact_content: texture_2d<f32>;
@group(0) @binding(3) var panel_content: texture_2d<f32>;
@group(1) @binding(0) var backdrop: texture_2d<f32>;

struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
}

@vertex fn vertex(@builtin(vertex_index) index: u32) -> Vertex {
    let uv = vec2f(f32((index << 1u) & 2u), f32(index & 2u));
    return Vertex(vec4f(uv * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), 0.0, 1.0), uv);
}

fn distance_at(p: vec2f) -> f32 {
    let half_extent = scene.body.zw * 0.5;
    let r = min(scene.extent.z, min(half_extent.x, half_extent.y));
    let extension = vec2f(0.0, scene.style.y * r * 0.5);
    let q = abs(p - scene.body.xy - half_extent + extension) - half_extent - extension + r;
    let outside = max(q, vec2f(0.0));
    let squared = outside * outside;
    return sqrt(sqrt(dot(squared, squared))) + min(max(q.x, q.y), 0.0) - r;
}

fn srgb_to_linear(c: vec3f) -> vec3f {
    return select(c / 12.92, pow((c + 0.055) / 1.055, vec3f(2.4)), c > vec3f(0.04045));
}

fn linear_to_srgb(c: vec3f) -> vec3f {
    let x = clamp(c, vec3f(0.0), vec3f(1.0));
    return select(x * 12.92, 1.055 * pow(x, vec3f(1.0 / 2.4)) - 0.055, x > vec3f(0.0031308));
}

fn over(top: vec4f, bottom: vec4f) -> vec4f {
    return top + bottom * (1.0 - top.a);
}

fn packed(c: vec3f, a: f32) -> vec4f {
    return vec4f(c * a, a);
}

fn decoded(c: vec4f) -> vec4f {
    return packed(srgb_to_linear(c.rgb / max(c.a, 0.00001)), c.a);
}

struct Glass {
    coverage: f32,
    depth: f32,
    normal: vec2f,
    bevel: f32,
    layer: vec4f,
    shadow: vec4f,
}

fn glass_at(p: vec2f) -> Glass {
    let d = distance_at(p);
    let sample_step = 0.3;
    let gradient = vec2f(
        distance_at(p + vec2f(sample_step, 0.0)) - distance_at(p - vec2f(sample_step, 0.0)),
        distance_at(p + vec2f(0.0, sample_step)) - distance_at(p - vec2f(0.0, sample_step))
    );
    let normal = gradient / max(length(gradient), 0.001);
    let aa = max(fwidth(d) * 0.67, 0.35);
    let screen_clip = select(1.0, step(scene.body.y, p.y), scene.style.y > 0.5);
    let coverage = (1.0 - smoothstep(-aa, aa, d)) * screen_clip;
    let depth = max(-d, 0.0);
    let bevel = 1.0 - smoothstep(0.0, min(scene.material.y, scene.body.w * 0.4), depth);
    let rim = 1.0 - smoothstep(0.12, scene.material.z + aa, abs(d + 0.36));
    let facing = clamp(dot(normal, vec2f(-0.54, -0.84)), -1.0, 1.0);
    let pointer_delta = p - scene.pointer.xy;
    let pointer_light = exp(-dot(pointer_delta, pointer_delta) / 4700.0)
        * (scene.pointer.z * 0.24 + scene.pointer.w * 0.30);
    let dark = scene.style.x;
    let specular = rim * (0.23 + 0.23 * max(facing, 0.0) + pointer_light) * mix(1.0, 0.68, dark);
    let relative_y = clamp((p.y - scene.body.y) / scene.body.w, 0.0, 1.0);
    let tint_top = mix(vec3f(0.055, 0.084, 0.118), vec3f(0.010, 0.013, 0.019), dark);
    let tint_bottom = mix(vec3f(0.012, 0.023, 0.043), vec3f(0.003, 0.005, 0.009), dark);
    let tint = mix(tint_top, tint_bottom, relative_y);
    let chrome = mix(vec3f(0.28, 0.46, 0.62), vec3f(0.88, 0.94, 1.0), clamp(facing + 0.28, 0.0, 1.0))
        * mix(vec3f(1.0), vec3f(0.52, 0.58, 0.64), dark);
    let black = scene.style.z;
    let body_color = mix(tint, vec3f(0.0012, 0.0014, 0.0018), black);
    let base = packed(body_color * (1.0 - bevel * 0.35), mix(scene.material.x, 0.94, scene.material.w));
    let rim_strength = mix(1.0, 0.16, black);
    let coating = over(packed(chrome, clamp((specular + bevel * 0.024) * rim_strength, 0.0, 0.75)), base);
    let shade_d = max(distance_at(p - vec2f(0.0, 1.5)), 0.0);
    let shadow = packed(vec3f(0.005, 0.009, 0.020),
        0.115 * (1.0 - smoothstep(0.0, 9.5, shade_d)) * (1.0 - coverage) * screen_clip);
    return Glass(coverage, depth, normal, bevel, coating, shadow);
}

fn content(uv: vec2f, coverage: f32) -> vec4f {
    let compact = decoded(textureSampleLevel(compact_content, linear_sampler, uv, 0.0));
    let panel = decoded(textureSampleLevel(panel_content, linear_sampler, uv, 0.0));
    return mix(compact, panel, smoothstep(0.12, 0.76, scene.extent.w)) * coverage;
}

fn output_color(c: vec4f) -> vec4f {
    return packed(linear_to_srgb(c.rgb / max(c.a, 0.00001)), clamp(c.a, 0.0, 1.0));
}

fn backing_opacity() -> f32 {
    return 1.0 - scene.style.w * smoothstep(0.12, 0.76, scene.extent.w);
}

@fragment fn compositor(in: Vertex) -> @location(0) vec4f {
    let g = glass_at(in.uv * scene.extent.xy);
    let backing = over(g.layer * g.coverage, g.shadow) * backing_opacity();
    return output_color(over(content(in.uv, g.coverage), backing));
}

@fragment fn texture_scene(in: Vertex) -> @location(0) vec4f {
    let p = in.uv * scene.extent.xy;
    let g = glass_at(p);
    let mean = scene.body.xy + scene.body.zw * 0.5;
    let pinch = (mean - p) * 0.018 * (1.0 - g.bevel);
    let offset = (g.normal * (-6.5 * g.bevel * g.bevel) + pinch) * scene.optics.x;
    let fringe = g.normal * g.bevel * g.bevel * scene.optics.y * scene.optics.x;
    let coord = in.uv + offset / scene.extent.xy;
    let split = fringe / scene.extent.xy;
    let lod = scene.optics.z * (1.0 - g.bevel * 0.91);
    let optical = vec3f(
        textureSampleLevel(backdrop, linear_sampler, coord + split, lod).r,
        textureSampleLevel(backdrop, linear_sampler, coord, lod).g,
        textureSampleLevel(backdrop, linear_sampler, coord - split, lod).b
    );
    let backing = backing_opacity();
    let refracted = over(g.layer, vec4f(optical, 1.0)) * (g.coverage * backing);
    let base = textureSampleLevel(backdrop, linear_sampler, in.uv, 0.0).rgb;
    return output_color(over(content(in.uv, g.coverage),
        over(refracted, over(g.shadow * backing, vec4f(base, 1.0) * scene.optics.w))));
}

@group(0) @binding(4) var mip_source: texture_2d<f32>;
@fragment fn downsample(in: Vertex) -> @location(0) vec4f {
    let step = 0.55 / vec2f(textureDimensions(mip_source));
    let a = textureSampleLevel(mip_source, linear_sampler, in.uv + step * vec2f(-1.0, -1.0), 0.0);
    let b = textureSampleLevel(mip_source, linear_sampler, in.uv + step * vec2f(1.0, -1.0), 0.0);
    let c = textureSampleLevel(mip_source, linear_sampler, in.uv + step * vec2f(-1.0, 1.0), 0.0);
    let d = textureSampleLevel(mip_source, linear_sampler, in.uv + step * vec2f(1.0, 1.0), 0.0);
    return (a + b + c + d) * 0.25;
}
