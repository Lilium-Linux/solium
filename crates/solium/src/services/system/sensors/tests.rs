//! The sensors against a stand-in proxy and a folder laid out as the
//! kernel's: this machine may have none.

use std::sync::atomic::{AtomicU32, Ordering};

use super::{
    super::bus::{
        Follower,
        tests::{Said, Stand, props, view},
    },
    *,
};

/// `/sys/bus/iio/devices` with one accelerometer, at a thousandth of a unit.
struct Folder(PathBuf);

impl Folder {
    fn new(reads: [i32; 3]) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let folder = Self(std::env::temp_dir().join(format!(
            "solium-iio-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )));
        let _ = std::fs::remove_dir_all(&folder.0);
        std::fs::create_dir_all(folder.0.join("iio:device0")).expect("a device");
        folder.write("in_accel_scale", "0.001");
        folder.reads(reads);
        folder
    }

    fn write(&self, file: &str, text: &str) {
        std::fs::write(self.0.join("iio:device0").join(file), format!("{text}\n"))
            .expect("written");
    }

    fn reads(&self, of: [i32; 3]) {
        for (axis, value) in ["x", "y", "z"].iter().zip(of) {
            self.write(&format!("in_accel_{axis}_raw"), &value.to_string());
        }
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn at(rate: f64) -> Settings {
    Settings {
        rate,
        smooth: Duration::ZERO,
        ..Settings::default()
    }
}

#[test]
fn the_proxy_is_asked_for_the_sensors_it_has_and_says_which_way_up() {
    let stand = Stand::new(
        PROXY,
        [(
            PROXY_PATH,
            PROXY,
            props([
                ("HasAccelerometer", true.into()),
                ("AccelerometerOrientation", "undefined".into()),
                ("HasAmbientLight", true.into()),
                ("LightLevel", 212.4_f64.into()),
                ("LightLevelUnit", "lux".into()),
                ("HasProximity", false.into()),
            ]),
        )],
    );
    for claim in ["ClaimAccelerometer", "ClaimLight"] {
        stand.answers(claim, |_, _| Said::Values(Vec::new()));
    }
    let follower = Follower::start(Some(stand.address.clone()), Proxy::default()).expect("one");
    let first = view(&follower, |view| view.available);
    assert_eq!(first.values["orientation"], Json::Null);
    assert_eq!(first.values["light"], Json::Number(212.0));
    assert_eq!(first.values["near"], Json::Null);
    stand.asked("ClaimAccelerometer");
    stand.asked("ClaimLight");
    stand.change(
        PROXY_PATH,
        PROXY,
        props([("AccelerometerOrientation", "left-up".into())]),
    );
    let turned = view(&follower, |view| view.values["orientation"] != Json::Null);
    assert_eq!(
        turned.values["orientation"],
        Json::Text("left-up".to_owned())
    );
    // Once each, and never for the one it has not got.
    let claims = stand.heard();
    let claims = claims.iter().filter(|each| each.contains("Claim")).count();
    assert_eq!(claims, 2);
}

fn next(motion: &Motion) -> View {
    match motion.facts.recv_timeout(Duration::from_secs(10)) {
        Ok(Fact::View(view)) => *view,
        other => panic!("a view: {other:?}"),
    }
}

/// Upright, down is the bottom of the screen; its right edge lowered, it is
/// that edge.
#[test]
fn the_lean_is_read_only_at_a_rate_and_told_only_when_it_moved() {
    let folder = Folder::new([0, -9810, 0]);
    assert!(Motion::start(&folder.0, at(0.0)).is_none(), "off by itself");
    let motion = Motion::start(&folder.0, at(500.0)).expect("an accelerometer");
    let tilt = |view: &View| (view.values["tiltX"].clone(), view.values["tiltY"].clone());
    let number = Json::Number;
    assert_eq!(tilt(&next(&motion)), (number(0.0), number(1.0)));
    std::thread::sleep(Duration::from_millis(60));
    assert!(motion.facts.try_recv().is_err(), "told of no movement");
    folder.reads([9810, 0, 0]);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while tilt(&next(&motion)) != (number(1.0), number(0.0)) {
        assert!(std::time::Instant::now() < deadline, "it never leaned");
    }
}

#[test]
fn a_sensor_mounted_another_way_is_read_on_the_screen_s_axes() {
    let folder = Folder::new([-9810, 0, 0]);
    folder.write("in_accel_mount_matrix", "0, 1, 0; 1, 0, 0; 0, 0, 1");
    let (accel, turn) = find(&folder.0);
    assert!(turn.is_none());
    let read = accel.expect("an accelerometer").read().expect("a reading");
    assert!(apart(read, [0.0, 9.81, 0.0]) < 1e-9, "{read:?}");
    for wrong in [
        "",
        "1, 0; 0, 1",
        "1, 0, 0; 1, 0, 0; 0, 0, 1",
        "a, b, c; d, e, f; g, h, i",
    ] {
        assert_eq!(matrix(wrong), None, "{wrong}");
    }
    // The base of a laptop is not its screen.
    folder.write("label", "accel-base");
    assert!(find(&folder.0).0.is_none());
}

#[test]
fn a_shaking_hand_moves_the_lean_slowly_and_ends_where_it_is_held() {
    let settings = Settings::default();
    let mut lean = Lean::new(settings, Duration::from_millis(16));
    lean.step([0.0, 9.81, 0.0], None).expect("the first");
    let first = lean.step([9.81, 0.0, 0.0], None).expect("it moved");
    let Json::Number(across) = first.values["tiltX"] else {
        panic!("a number");
    };
    assert!((0.05..0.3).contains(&across), "{across}");
    for _ in 0..200 {
        lean.step([9.81, 0.0, 0.0], None);
    }
    let (held, _) = lean.told.expect("told");
    assert!(held[0] > 0.999, "{held:?}");
}
