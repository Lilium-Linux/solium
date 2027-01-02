// The ball lit from the front: a point darkens as it turns from you.
vec4 sol_effect(vec2 uv) {
    vec4 window = sol_tex(uv);
    vec2 angle = (sol_to_pane(uv) - 0.5) * radians(vec2(p_around, p_over)) * sol_progress;
    float turn = angle.x + radians(p_turn) * sol_progress;
    float lean = radians(p_tilt) * sol_progress;
    float facing = cos(angle.y) * cos(turn) * cos(lean) - sin(angle.y) * sin(lean);
    float light = 1.0 - p_shade * sol_clamped * (1.0 - clamp(facing, 0.0, 1.0));
    return vec4(window.rgb * light, window.a);
}
