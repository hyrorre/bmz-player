// Converts the offscreen frame to NV12 for video encoders.
// Each invocation writes a 4x2 pixel block: two words of luma and one word of
// interleaved chroma. The coefficients are BT.601 limited range, the conversion
// FFmpeg applies to untagged RGB input, so readback output keeps its colors.

@group(0) @binding(0) var frame: texture_2d<f32>;
@group(0) @binding(1) var<storage, read_write> planes: array<u32>;

fn to_byte(value: f32) -> u32 {
    return u32(clamp(floor(value + 0.5), 0.0, 255.0));
}

fn luma(rgb: vec3<f32>) -> u32 {
    return to_byte(16.0 + dot(rgb, vec3<f32>(65.481, 128.553, 24.966)));
}

fn chroma(rgb: vec3<f32>) -> vec2<u32> {
    let u = 128.0 + dot(rgb, vec3<f32>(-37.797, -74.203, 112.0));
    let v = 128.0 + dot(rgb, vec3<f32>(112.0, -93.786, -18.214));
    return vec2<u32>(to_byte(u), to_byte(v));
}

fn pack(bytes: vec4<u32>) -> u32 {
    return bytes.x | (bytes.y << 8u) | (bytes.z << 16u) | (bytes.w << 24u);
}

@compute @workgroup_size(16, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(frame);
    let blocks = vec2<u32>(size.x / 4u, size.y / 2u);
    if (id.x >= blocks.x || id.y >= blocks.y) {
        return;
    }
    let x = id.x * 4u;
    let y = id.y * 2u;
    var top: array<vec3<f32>, 4>;
    var bottom: array<vec3<f32>, 4>;
    for (var i = 0u; i < 4u; i++) {
        top[i] = textureLoad(frame, vec2<u32>(x + i, y), 0).rgb;
        bottom[i] = textureLoad(frame, vec2<u32>(x + i, y + 1u), 0).rgb;
    }
    let row_words = size.x / 4u;
    planes[y * row_words + id.x] =
        pack(vec4<u32>(luma(top[0]), luma(top[1]), luma(top[2]), luma(top[3])));
    planes[(y + 1u) * row_words + id.x] =
        pack(vec4<u32>(luma(bottom[0]), luma(bottom[1]), luma(bottom[2]), luma(bottom[3])));
    let left = chroma((top[0] + top[1] + bottom[0] + bottom[1]) * 0.25);
    let right = chroma((top[2] + top[3] + bottom[2] + bottom[3]) * 0.25);
    let chroma_base = size.x * size.y / 4u;
    planes[chroma_base + id.y * row_words + id.x] = pack(vec4<u32>(left.x, left.y, right.x, right.y));
}
