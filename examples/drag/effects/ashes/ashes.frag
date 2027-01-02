// A number from 0 to 1 that is the same for a flake in every frame.
float flake(vec2 cell) {
    return fract(sin(dot(cell, vec2(12.9898, 78.233))) * 43758.5453);
}

vec4 sol_effect(vec2 uv) {
    vec4 had = sol_tex(uv);
    float grey = dot(had.rgb, vec3(0.299, 0.587, 0.114));
    vec3 ash = vec3(grey) * vec3(0.78, 0.74, 0.72);
    vec2 p = sol_to_content(uv);
    vec2 size = sol_content.zw * sol_box_px;
    float down = clamp(p.y / max(size.y, 1.0), 0.0, 1.0);
    float gone = smoothstep(0.45, 1.0, down) * p_eaten;
    float kept = step(gone, flake(floor(p / p_grain)));
    return vec4(mix(had.rgb, ash, p_amount), had.a) * kept;
}
