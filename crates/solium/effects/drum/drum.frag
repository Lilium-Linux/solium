// What turns away darkens, all the way round to the back.
vec4 sol_effect(vec2 uv) {
    vec4 menu = sol_tex(uv);
    float height = sol_size.y / sol_scale;
    float front = clamp(p_front, 0.0, height);
    float turned = (sol_to_pane(uv).y - front / height) * radians(p_around) * sol_progress;
    float light = 1.0 - p_shade * (0.5 - 0.5 * cos(turned));
    return vec4(menu.rgb * light, menu.a);
}
