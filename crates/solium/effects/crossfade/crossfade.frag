// `sol_old` is the window from before its size changed, `sol_tex` the window
// as it is now, drawing as it draws; the progress goes from 1 to 0.
vec4 sol_effect(vec2 uv) {
    return mix(sol_tex(uv), sol_old(uv), sol_clamped);
}
