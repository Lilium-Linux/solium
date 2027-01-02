//! The arithmetic between a surface's values, the frame's, and a display's.
//!
//! **The frame's own space is the desktop's as it has always been**: sRGB's
//! primaries and values encoded for a display of gamma 2.2, with 1.0 at the
//! white of everything that is not HDR. In 16-bit float it goes on past 1.0
//! for light brighter than that white, and below 0 for colours outside
//! sRGB. So nothing that draws a window, a frame or an effect changes for an
//! HDR monitor, translucency looks as it does on the monitor beside it, and
//! only what is *not* sRGB is converted, where it is drawn.
//!
//! **Gamma 2.2, not sRGB's two-piece curve**, is what takes those values to
//! light. IEC 61966-2-1 gives the two-piece function for encoding and a
//! gamma of 2.2 for the display it is shown on, and displays are made that
//! way. Undone with the two-piece curve instead, the shadows of every SDR
//! window come out lighter than the same monitor shows them in SDR.

/// Three rows of three.
pub(crate) type Matrix = [[f64; 3]; 3];

/// Linear sRGB (BT.709 primaries) to linear BT.2020, both of white D65
/// (ITU-R BT.2087). `tests::the_matrices_are_what_the_primaries_make_them`.
pub(crate) const SRGB_TO_BT2020: Matrix = [
    [0.627_403_9, 0.329_283_0, 0.043_313_1],
    [0.069_097_3, 0.919_540_4, 0.011_362_3],
    [0.016_391_4, 0.088_013_3, 0.895_595_3],
];

/// The way back.
pub(crate) const BT2020_TO_SRGB: Matrix = [
    [1.660_491_0, -0.587_641_1, -0.072_849_9],
    [-0.124_550_5, 1.132_899_9, -0.008_349_4],
    [-0.018_150_8, -0.100_578_9, 1.118_729_7],
];

/// Linear Display P3 to linear sRGB.
pub(crate) const P3_TO_SRGB: Matrix = [
    [1.224_940_2, -0.224_940_2, 0.0],
    [-0.042_056_9, 1.042_056_9, 0.0],
    [-0.019_637_6, -0.078_636_0, 1.098_273_6],
];

pub(crate) const IDENTITY: Matrix = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

/// As GL takes it: a column after a column.
pub(crate) fn columns(matrix: &Matrix) -> [f32; 9] {
    let mut out = [0.0; 9];
    for (row, values) in matrix.iter().enumerate() {
        for (column, value) in values.iter().enumerate() {
            #[expect(clippy::cast_possible_truncation, reason = "a GL uniform")]
            let value = *value as f32;
            if let Some(held) = out.get_mut(column * 3 + row) {
                *held = value;
            }
        }
    }
    out
}

/// The head every texture program of smithay's has, `colour` the texture's.
const HEAD: &str = r"#version 100

//_DEFINES_

#if defined(EXTERNAL)
#extension GL_OES_EGL_image_external : require
#endif

#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif
#if defined(EXTERNAL)
uniform samplerExternalOES tex;
#else
uniform sampler2D tex;
#endif

uniform float alpha;
varying vec2 v_coords;

#if defined(DEBUG_FLAGS)
uniform float tint;
#endif
";

/// The finished frame for a display in PQ and BT.2020: `white` and `peak`
/// are nits over 10000. What is brighter than the panel is cut at its peak,
/// which is the light it was told to expect. The curve is SMPTE ST 2084's.
/// `canvas::tests::a_frame_is_encoded_as_the_standards_say`.
pub(crate) fn encode_source() -> String {
    format!(
        "{HEAD}{}",
        r"
uniform mat3 to_display;
uniform float white;
uniform float peak;

vec3 pq(vec3 light) {
    vec3 y = pow(light, vec3(0.1593017578125));
    return pow((0.8359375 + 18.8515625 * y) / (1.0 + 18.6875 * y), vec3(78.84375));
}

void main() {
    vec3 held = texture2D(tex, v_coords).rgb;
    vec3 light = sign(held) * pow(abs(held), vec3(2.2)) * white;
    light = clamp(to_display * light, 0.0, peak);
    gl_FragColor = vec4(pq(light), 1.0) * alpha;
#if defined(DEBUG_FLAGS)
    if (tint == 1.0)
        gl_FragColor = vec4(0.0, 0.2, 0.0, 0.2) + gl_FragColor * 0.8;
#endif
}
"
    )
}

/// A described surface's values into the frame's (`crate::colour`), as a
/// function another program calls on what it read from the texture.
///
/// `transfer` picks the curve: 0 a power of `exponent`, 1 PQ, 2 linear, 3
/// sRGB's two pieces. `gain` is what a decoded 1.0 is, in whites. The alpha
/// is over the encoded values, as the protocol has it, so it is taken off
/// before the curve and put back after.
const INTO_FRAME: &str = r"
uniform float transfer;
uniform float exponent;
uniform float gain;
uniform mat3 to_frame;

vec4 into_frame(vec4 read) {
#if defined(NO_ALPHA)
    read.a = 1.0;
#endif
    if (read.a <= 0.0)
        return vec4(0.0);
    vec3 held = read.rgb / read.a;
    vec3 size = abs(held);
    vec3 light;
    if (transfer < 0.5) {
        light = pow(size, vec3(exponent));
    } else if (transfer < 1.5) {
        vec3 root = pow(min(size, 1.0), vec3(1.0 / 78.84375));
        light = pow(max(root - 0.8359375, 0.0) / (18.8515625 - 18.6875 * root),
                    vec3(1.0 / 0.1593017578125));
    } else if (transfer < 2.5) {
        light = size;
    } else {
        light = mix(size / 12.92, pow((size + 0.055) / 1.055, vec3(2.4)),
                    step(0.04045, size));
    }
    light = to_frame * (sign(held) * light * gain);
    return vec4(sign(light) * pow(abs(light), vec3(1.0 / 2.2)) * read.a, read.a);
}
";

/// The line of a texture program that reads the texture.
const READ: &str = "vec4 colour = texture2D(tex, v_coords);";
/// The same, converted.
const READ_INTO_FRAME: &str = "vec4 colour = into_frame(texture2D(tex, v_coords));";

/// `source`, a texture program, with what it reads converted into the
/// frame's space. `None` for one that does not read its texture with the
/// line this replaces. `tests::each_program_reads_its_texture_converted`.
pub(crate) fn converted(source: &str) -> Option<String> {
    (source.contains(READ) && source.contains("void main()")).then(|| {
        source
            .replacen("void main()", &format!("{INTO_FRAME}\nvoid main()"), 1)
            .replacen(READ, READ_INTO_FRAME, 1)
    })
}

/// A surface drawn as smithay draws one, for [`converted`].
pub(crate) fn plain_source() -> String {
    format!(
        "{HEAD}{}",
        r"
void main() {
    vec4 colour = texture2D(tex, v_coords);
#if defined(NO_ALPHA)
    colour = vec4(colour.rgb, 1.0);
#endif
    gl_FragColor = colour * alpha;
#if defined(DEBUG_FLAGS)
    if (tint == 1.0)
        gl_FragColor = vec4(0.0, 0.2, 0.0, 0.2) + gl_FragColor * 0.8;
#endif
}
"
    )
}

/// The same arithmetic on the CPU, from the standards rather than from the
/// shaders, for the tests that hold the shaders to it.
#[cfg(test)]
pub(crate) mod reference {
    use super::Matrix;

    pub(crate) fn times(matrix: &Matrix, by: [f64; 3]) -> [f64; 3] {
        matrix.map(|row| row.iter().zip(by).map(|(a, b)| a * b).sum())
    }

    /// ST 2084's inverse EOTF, of nits.
    pub(crate) fn pq(nits: f64) -> f64 {
        let (m1, m2) = (2610.0 / 16384.0, 2523.0 / 4096.0 * 128.0);
        let (c1, c2, c3) = (
            3424.0 / 4096.0,
            2413.0 / 4096.0 * 32.0,
            2392.0 / 4096.0 * 32.0,
        );
        let y = (nits / 10_000.0).powf(m1);
        ((c1 + c2 * y) / (1.0 + c3 * y)).powf(m2)
    }

    /// Gamma 2.2 through zero.
    pub(crate) fn shown(value: f64) -> f64 {
        value.signum() * value.abs().powf(2.2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A space's matrix to XYZ, from its primaries and white.
    fn to_xyz(primaries: [(f64, f64); 4]) -> Matrix {
        let column = |(x, y): (f64, f64)| [x / y, 1.0, (1.0 - x - y) / y];
        let [r, g, b, w] = primaries.map(column);
        let raw = [0, 1, 2].map(|row| [r[row], g[row], b[row]]);
        let scale = reference::times(&inverse(&raw), w);
        raw.map(|row| [row[0] * scale[0], row[1] * scale[1], row[2] * scale[2]])
    }

    fn inverse(m: &Matrix) -> Matrix {
        let minor = |r: usize, c: usize| {
            let (a, b) = ((r + 1) % 3, (r + 2) % 3);
            let (d, e) = ((c + 1) % 3, (c + 2) % 3);
            m[a][d] * m[b][e] - m[a][e] * m[b][d]
        };
        let det: f64 = (0..3).map(|c| m[0][c] * minor(0, c)).sum();
        [0, 1, 2].map(|row| [0, 1, 2].map(|column| minor(column, row) / det))
    }

    fn between(from: [(f64, f64); 4], to: [(f64, f64); 4]) -> Matrix {
        let (from, back) = (to_xyz(from), inverse(&to_xyz(to)));
        let columns =
            [0, 1, 2].map(|c| reference::times(&back, [from[0][c], from[1][c], from[2][c]]));
        [0, 1, 2].map(|row| [columns[0][row], columns[1][row], columns[2][row]])
    }

    #[test]
    fn the_matrices_are_what_the_primaries_make_them() {
        const WHITE: (f64, f64) = (0.3127, 0.3290);
        let srgb = [(0.64, 0.33), (0.30, 0.60), (0.15, 0.06), WHITE];
        let p3 = [(0.680, 0.320), (0.265, 0.690), (0.150, 0.060), WHITE];
        let bt2020 = crate::hdr::edid::BT2020;
        for (name, ours, made) in [
            ("sRGB to BT.2020", SRGB_TO_BT2020, between(srgb, bt2020)),
            ("BT.2020 to sRGB", BT2020_TO_SRGB, between(bt2020, srgb)),
            ("P3 to sRGB", P3_TO_SRGB, between(p3, srgb)),
        ] {
            for (row, made) in ours.iter().zip(made) {
                for (value, made) in row.iter().zip(made) {
                    assert!((value - made).abs() < 2e-5, "{name}: {value} is {made}");
                }
                let white: f64 = row.iter().sum();
                assert!((white - 1.0).abs() < 2e-6, "{name}: white moved to {white}");
            }
        }
    }

    /// The reference itself, against values ITU-R BT.2408 and ST 2084 give.
    #[test]
    fn the_reference_curve_is_the_standards() {
        for (nits, value) in [(0.0, 0.0), (100.0, 0.508), (203.0, 0.581), (1000.0, 0.752)] {
            let ours = reference::pq(nits);
            assert!((ours - value).abs() < 0.0006, "{nits} nits: {ours}");
        }
        assert!((reference::pq(10_000.0) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn a_matrix_is_handed_to_gl_by_columns() {
        let held = columns(&[[1.0, 2.0, 3.0], [4.0, 5.0, 6.0], [7.0, 8.0, 9.0]]);
        assert_eq!(held, [1.0, 4.0, 7.0, 2.0, 5.0, 8.0, 3.0, 6.0, 9.0]);
    }

    #[test]
    fn each_program_reads_its_texture_converted() {
        for source in [
            plain_source(),
            solium_effects::fragment::CLIPPED_SURFACE.to_owned(),
        ] {
            let made = converted(&source).expect("it reads its texture");
            assert!(made.starts_with("#version 100\n"));
            assert_eq!(made.matches("texture2D(tex").count(), 1);
            assert!(made.contains(READ_INTO_FRAME));
            let names: Vec<_> = crate::pass::registration(&made)
                .into_iter()
                .map(|uniform| uniform.name.into_owned())
                .collect();
            for uniform in ["transfer", "exponent", "gain", "to_frame"] {
                assert!(names.iter().any(|name| name == uniform), "{uniform}");
            }
        }
        assert_eq!(converted("void main() {}"), None);
    }
}
