// The menu rolled round a cylinder that touches the screen along the line in
// front, a length on it the same length round it. On the way there it is a
// piece of a larger cylinder, which at no progress at all is flat.
vec3 sol_mesh(vec2 uv) {
    vec2 flat_at = sol_at(sol_from, uv);
    float p = sol_progress;
    if (p < 1e-4) { return vec3(flat_at, 0.0); }
    float height = sol_from.w;
    float front = clamp(p_front, 0.0, height);
    float radius = height / (radians(p_around) * p);
    float turned = (uv.y * height - front) / radius;
    // The drum whole inside the menu's own height.
    float full = height / radians(p_around);
    float stands = mix(full, height - full, p_stand);
    float middle = sol_from.y + mix(front, stands, sol_clamped);
    return vec3(flat_at.x, middle + radius * sin(turned), radius * (cos(turned) - 1.0));
}
