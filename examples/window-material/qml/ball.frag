VARYING vec3 facing;
VARYING vec2 at;

// The window's own pixels, and as it gets round, some light on it.
void MAIN()
{
    vec4 pixel = texture(window, at);
    float light = 0.45 + 0.55 * clamp(dot(normalize(facing), normalize(vec3(-0.3, 0.5, 0.8))), 0.0, 1.0);
    FRAGCOLOR = vec4(pixel.rgb * mix(1.0, light, clamp(ball, 0.0, 1.0)), pixel.a);
}
