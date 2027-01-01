// Each panel lit by how it has turned: the ones that lean back darken, the
// ones that lean toward you less so. `turned` is `fold.vert`'s.
vec4 sol_effect(vec2 uv) {
    vec4 window = sol_tex(uv);
    float panels = float(p_panels);
    float k = clamp(floor(sol_phase(sol_to_pane(uv)) * panels), 0.0, panels - 1.0);
    float late = k / max(panels - 1.0, 1.0);
    float t = clamp(sol_progress * (1.0 + p_spread) - late * p_spread, 0.0, 1.0);
    float lean = sin(t * 1.5707963);
    float side = mod(k, 2.0) < 0.5 ? 1.0 : 0.45;
    return vec4(window.rgb * (1.0 - p_shade * lean * side), window.a);
}
