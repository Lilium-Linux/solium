VARYING vec3 facing;
VARYING vec2 at;

// The sheet at its window's size, and the same sheet wrapped round a ball;
// `ball` says how far between the two it is.
void MAIN()
{
    const float pi = 3.14159265;
    vec3 flat_ = vec3(VERTEX.xy * area, 0.0);
    float along = VERTEX.x * 2.0 * pi;
    float up = VERTEX.y * pi;
    vec3 out_ = vec3(cos(up) * sin(along), sin(up), cos(up) * cos(along));
    float radius = 0.32 * min(area.x, area.y);

    at = UV0;
    facing = normalize((MODEL_MATRIX * vec4(mix(vec3(0.0, 0.0, 1.0), out_, ball), 0.0)).xyz);
    POSITION = MODELVIEWPROJECTION_MATRIX * vec4(mix(flat_, out_ * radius, ball), 1.0);
}
