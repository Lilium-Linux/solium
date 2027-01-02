// A line just inside the part's edge and a glow just outside it, lit where the
// light is: `turn` is how far behind the head a pixel is, in turns.
vec4 sol_effect(vec2 uv) {
    vec2 px = sol_to_content(uv);
    float d = sol_sdf(px);
    vec2 from = px / (sol_content.zw * sol_box_px) - 0.5;
    float turn = fract(atan(from.y, from.x) / 6.2831853 - sol_time * p_speed);
    // Brightest at the head, gone a trail behind it, with a soft leading edge.
    float lit = smoothstep(1.0 - p_trail, 1.0, turn) * (1.0 - smoothstep(0.995, 1.0, turn));
    float line = smoothstep(-p_width - 0.5, -p_width + 0.5, d) * (1.0 - smoothstep(-0.5, 0.5, d));
    float out_by = max(d, 0.0) / max(p_glow, 0.001);
    float halo = d > 0.0 ? 0.55 * exp(-4.0 * out_by) * (1.0 - smoothstep(0.7, 1.0, out_by)) : 0.0;
    float a = max(line, halo) * lit * p_color.a;
    return vec4(p_color.rgb * a, a);
}
