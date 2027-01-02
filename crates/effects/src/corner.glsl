// A rounded box's signed distance, its corners arcs, or at a `smoothing`
// above 0 bends that ease into the sides: the one definition on the GPU,
// joined into every shader that cuts by radii. `corner.rs` is the same curve
// on the CPU, held to the same numbers, and derives it. No name here begins
// with `sol_`, which is the prelude's public vocabulary.
//
// `at` from the box's middle, `r` already no more than half its shorter side.
float solium_rounded(vec2 at, vec2 half_size, float r, float smoothing) {
    if (smoothing <= 0.0 || r <= 0.0) {
        vec2 p = abs(at) - (half_size - vec2(r));
        return min(max(p.x, p.y), 0.0) + length(max(p, 0.0)) - r;
    }
    vec2 p = abs(at);
    // Each side's reach from the box's corner, and how far into it the point
    // is, in reaches.
    vec2 a = min(vec2(r * (1.0 + smoothing)), half_size);
    vec2 q = (p - (half_size - a)) / a;
    if (min(q.x, q.y) <= 0.0) return max(p.x - half_size.x, p.y - half_size.y);
    // 0.29289... is 1 - 1/sqrt(2).
    vec2 n = log(2.0) / -log(1.0 - (1.0 - sqrt(0.5)) * r / a);
    vec2 f = pow(q, n);
    float sum = f.x + f.y;
    // Too near the inner corner for a float: far inside.
    if (sum <= 0.0) return max(p.x - half_size.x, p.y - half_size.y);
    float m = dot(n, f) / sum;
    float h = pow(sum, 1.0 / m);
    return (h - 1.0) * m * sum / (h * length(n * f / (q * a)));
}
