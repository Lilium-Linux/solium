// The window as a paper screen. Panel by panel from the edge that leads, each
// turned by its own angle, one toward you and the next away, its length kept;
// where the middle of the window comes to is put back where it was, so the
// whole closes onto its middle line and, edge on, is nothing.

// How far panel `k` has turned, in radians. `fold.frag` has the same.
float turned(float k) {
    float late = k / max(float(p_panels) - 1.0, 1.0);
    float t = clamp(sol_progress * (1.0 + p_spread) - late * p_spread, 0.0, 1.0);
    return t * 1.5707963;
}

// Where the point `s` panels along the folded window is: how far along, and
// how near. Past either edge it goes on along the panel there.
vec2 folded(float s, float side) {
    vec2 at = vec2(0.0);
    for (int i = 0; i < p_panels; i++) {
        float k = float(i);
        float angle = turned(k);
        float here = i == p_panels - 1 ? s - k : min(s - k, 1.0);
        if (i > 0 && here <= 0.0) { break; }
        float way = i % 2 == 0 ? 1.0 : -1.0;
        at += here * side * vec2(cos(angle), way * sin(angle));
    }
    return at;
}

vec3 sol_mesh(vec2 uv) {
    bool sideways = sol_axis > 1;
    float length_ = sideways ? sol_from.z : sol_from.w;
    float panels = float(p_panels);
    float side = length_ / panels;
    vec2 at = folded(sol_phase(uv) * panels, side) - folded(panels * 0.5, side);
    // `sol_phase` runs from the edge that leads.
    float way = (sol_axis == 0 || sol_axis == 3) ? -1.0 : 1.0;
    vec2 middle = sol_from.xy + sol_from.zw * 0.5;
    vec2 flat_at = sol_at(sol_from, uv);
    float along = way * at.x;
    return vec3(sideways ? vec2(middle.x + along, flat_at.y) : vec2(flat_at.x, middle.y + along), at.y);
}
