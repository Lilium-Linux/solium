// The window on a ball: across it is round the ball and down it is from pole
// to pole. On the way there it is a smaller and smaller piece of a larger and
// larger ball, which at no progress at all is flat.
vec3 sol_mesh(vec2 uv) {
    vec2 flat_at = sol_at(sol_from, uv);
    float p = sol_progress;
    if (p < 1e-4) { return vec3(flat_at, 0.0); }
    vec2 middle = sol_from.xy + sol_from.zw * 0.5;
    vec2 whole = radians(vec2(p_around, p_over));
    float radius = min(sol_from.z, sol_from.w) * 0.5 * p_size;
    // How many pixels a radian is, each way: what keeps a flat window its
    // size, and the ball's radius once it is one.
    vec2 round_ = mix(sol_from.zw / whole, vec2(radius), sol_clamped) / p;
    vec2 angle = (uv - 0.5) * whole * p;
    // Turned about its axis, then leant.
    float turn = angle.x + radians(p_turn) * p;
    vec3 at = vec3(cos(angle.y) * sin(turn), sin(angle.y), cos(angle.y) * cos(turn));
    float lean = radians(p_tilt) * p;
    at.yz = vec2(at.y * cos(lean) + at.z * sin(lean), at.z * cos(lean) - at.y * sin(lean));
    float deep = mix(min(round_.x, round_.y), radius, sol_clamped);
    return vec3(middle + at.xy * round_, (at.z - 1.0) * deep);
}
