// The burn. Every point of the window has a moment the fire reaches it, from
// 0 (first) to 1 (last): patches of noise, and lower ones sooner. The front
// passes through those moments as the effect goes, and what a point shows is
// how far the front is from its own: itself, charred, glowing, gone.

// When the fire reaches the point `px`, in pixels from the window's corner.
float moment(vec2 px, vec2 size) {
    vec2 at = px / p_grain + sol_seed * 71.0;
    float patches = sol_noise(at) * 0.58 + sol_noise(at * 2.7) * 0.28 + sol_noise(at * 7.9) * 0.14;
    return mix(patches, 1.0 - clamp(px.y / size.y, 0.0, 1.0), p_rise * 0.85 + patches * 0.1);
}

// One layer of embers: a spark in some of the cells of a grid that climbs as
// the fire goes, lit for the part of the burn that is its own.
float embers(vec2 px, float cell, float speed, float salt) {
    vec2 at = px / cell + vec2(salt * 7.3 + sol_seed * 31.0, sol_clamped * speed);
    vec2 id = floor(at);
    float chance = sol_hash(id + salt);
    vec2 middle = vec2(0.5) + 0.3 * vec2(sin(chance * 40.0 + sol_clamped * 9.0), cos(chance * 57.0));
    float lit = smoothstep(0.0, 0.1, 0.12 - abs(sol_clamped - 0.15 - chance * 0.7));
    return step(0.62, sol_hash(id * 1.7 + salt)) * lit * smoothstep(0.16, 0.02, length(at - id - middle));
}

vec4 sol_effect(vec2 uv) {
    vec4 window = sol_tex(uv);
    vec2 size = sol_content.zw * sol_box_px;
    vec2 px = sol_to_content(uv);
    // Past both ends by the rim, so at 0 nothing of it has started and at 1
    // nothing of it is left.
    float front = mix(-p_rim, 1.0 + p_rim, sol_clamped);
    float ahead = moment(px, size) - front;
    float kept = smoothstep(0.0, 0.25 * p_rim, ahead);
    float charred = mix(0.12, 1.0, smoothstep(0.0, p_rim, ahead));
    // Hottest at the front itself, thin where it has passed and a soft glow
    // over what it is coming to. By the window's shape and not its pixels, so
    // a see-through one burns as brightly.
    float glow = ahead < 0.0 ? 1.0 - smoothstep(0.0, 0.3 * p_rim, -ahead)
                             : 1.0 - smoothstep(0.0, p_rim, ahead);
    glow *= glow * p_colour.a * max(window.a, sol_shape(uv));
    vec3 hot = mix(p_colour.rgb, vec3(1.0, 0.93, 0.7), smoothstep(0.55, 1.0, glow));
    vec4 burnt = vec4(window.rgb * charred, window.a) * kept;
    burnt = mix(burnt, vec4(hot, 1.0), clamp(glow, 0.0, 1.0));
    if (p_embers > 0.0) {
        // Over what has burnt and round the window, never over what is whole,
        // and gone before the edge of the room they have.
        vec2 past = max(max(-px, px - size), 0.0);
        float room = 1.0 - smoothstep(0.4, 1.0, max(past.x, past.y) / (sol_content.x * sol_box_px.x + 0.001));
        float spark = embers(px, 26.0, 9.0, 1.0) + embers(px, 17.0, 14.0, 2.0) * 0.8;
        spark *= (1.0 - smoothstep(-p_rim, 0.0, ahead)) * room * p_colour.a;
        burnt += vec4(hot, 1.0) * clamp(spark, 0.0, 1.0) * (1.0 - burnt.a);
    }
    return burnt;
}
