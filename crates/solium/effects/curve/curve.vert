// The window laid on a cylinder that touches its middle. The way it bends is
// `sol_axis`: left or right bends the left and right edges, up or down the
// top and bottom. A length along the window is the same length along the arc,
// so nothing on it is stretched.
vec3 sol_mesh(vec2 uv) {
    vec2 flat_at = sol_at(sol_from, uv);
    float angle = radians(p_amount) * sol_progress;
    if (abs(angle) < 1e-4) { return vec3(flat_at, 0.0); }
    bool sideways = sol_axis > 1;
    vec2 middle = sol_from.xy + sol_from.zw * 0.5;
    float along = sideways ? flat_at.x - middle.x : flat_at.y - middle.y;
    float radius = (sideways ? sol_from.z : sol_from.w) / angle;
    float bent = radius * sin(along / radius);
    float depth = radius * (1.0 - cos(along / radius));
    return vec3(sideways ? vec2(middle.x + bent, flat_at.y) : vec2(flat_at.x, middle.y + bent), depth);
}
