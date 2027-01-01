// What is held stays in the hand, and what is farther from it is farther
// behind: all of the lag at `soft` pixels away, and never more than `most`,
// which it comes up to and does not stop at, so a throw is not a stretch.
vec3 sol_mesh(vec2 uv) {
    vec2 flat_at = sol_at(sol_from, uv);
    float behind = length(sol_lag);
    if (behind < 1e-4 || p_most <= 0.0) { return vec3(flat_at, 0.0); }
    vec2 lag = sol_lag * (p_most / (p_most + behind));
    vec2 from_hand = flat_at - sol_at(sol_from, sol_grab);
    float far = dot(from_hand, from_hand) / (p_soft * p_soft);
    float gives = far / (1.0 + far);
    return vec3(flat_at + lag * gives, -p_lift * length(lag) * gives);
}
