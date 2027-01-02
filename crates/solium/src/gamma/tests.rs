//! The tables, and `zwlr_gamma_control_v1` against real clients over socket
//! pairs.

use super::*;

/// What a PQ or an sRGB signal value is, in light.
fn light(value: u16, hdr: bool) -> f64 {
    let value = f64::from(value) / 65535.0;
    if hdr {
        nits(value)
    } else {
        value.powf(SDR_GAMMA)
    }
}

#[test]
fn neutral_is_no_table_and_warm_takes_blue_first() {
    assert!(Table::Plain.build(256).is_none());
    let gains = gains(1e6 / 3400.0, false);
    assert!((gains[0] - 1.0).abs() < 1e-9, "nothing is made brighter");
    assert!(
        gains[1] < 0.9 && gains[2] < 0.5 && gains[2] > 0.1,
        "{gains:?}"
    );
    for gain in super::gains(night::NEUTRAL, false) {
        assert!((gain - 1.0).abs() < 1e-9);
    }
    let table = Table::Warm {
        mireds: 29411,
        hdr: None,
    }
    .build(1024)
    .expect("a table");
    assert_eq!(table.len(), 1024);
    assert_eq!(table[0], [0, 0, 0]);
    assert_eq!(table[1023][0], 65535);
    assert!(
        table
            .windows(2)
            .all(|pair| (0..3).all(|c| pair[0][c] <= pair[1][c]))
    );
    // The same share of the light at every level, so greys keep one tint.
    for entry in [200, 500, 1000] {
        let [r, _, b] = table[entry];
        let share = light(b, false) / light(r, false);
        assert!((share - gains[2]).abs() < 0.01, "{share} at {entry}");
    }
}

#[test]
fn on_an_hdr_monitor_the_same_warmth_is_the_same_light() {
    let mireds = 30000;
    let hdr = Table::Warm {
        mireds,
        hdr: Some(203),
    }
    .build(4096)
    .expect("a table");
    let gains = gains(300.0, true);
    for entry in [1000usize, 2000, 3000, 4000] {
        let shown = light(hdr[entry][2], true);
        let sent = nits(entry as f64 / 4095.0);
        assert!(
            (shown / sent - gains[2]).abs() < 0.01,
            "{shown} of {sent} nits at {entry}"
        );
    }
    // A client's table, made for SDR: half the signal of blue is the same
    // light of it on SDR white, and a highlight brighter than white keeps
    // white's tint.
    let size = 256usize;
    let whole = |index: usize| (index * 65535 / (size - 1)) as u16;
    let ramp = Ramp(
        (0..size)
            .map(whole)
            .chain((0..size).map(whole))
            .chain((0..size).map(|index| whole(index) / 2))
            .collect(),
    );
    let table = Table::Client {
        ramp: Arc::new(ramp),
        hdr: Some(203),
    }
    .build(4096)
    .expect("a table");
    let wanted = 0.5_f64.powf(SDR_GAMMA);
    for bright in [50.0, 203.0, 800.0] {
        let entry = (pq(bright) * 4095.0).round() as usize;
        let sent = nits(entry as f64 / 4095.0);
        let [red, _, blue] = table[entry].map(|value| light(value, true));
        assert!((red / sent - 1.0).abs() < 0.02, "red {red} of {sent}");
        assert!((blue / sent - wanted).abs() < 0.02, "blue {blue} of {sent}");
    }
}

/// A client's table on a monitor in SDR is that table, resampled only where
/// the sizes differ.
#[test]
fn a_clients_table_is_set_as_it_came() {
    let ramp = Arc::new(Ramp((0..12u16).map(|value| value * 1000).collect()));
    let table = Table::Client {
        ramp: ramp.clone(),
        hdr: None,
    };
    assert_eq!(
        table.build(4).expect("a table"),
        [
            [0, 4000, 8000],
            [1000, 5000, 9000],
            [2000, 6000, 10000],
            [3000, 7000, 11000]
        ]
    );
    // The same one again is the same table, and another is not, however
    // alike.
    assert_eq!(table, Table::Client { ramp, hdr: None });
    let other = Arc::new(Ramp((0..12u16).map(|value| value * 1000).collect()));
    assert_ne!(
        table,
        Table::Client {
            ramp: other,
            hdr: None
        }
    );
}

#[test]
fn a_table_that_is_no_file_or_too_short_is_refused() {
    let file = |bytes: usize| {
        use std::io::Write as _;
        let mut file = tempfile();
        file.write_all(&vec![1; bytes]).expect("written");
        std::os::fd::OwnedFd::from(file)
    };
    assert!(read(file(4 * 3 * 2), 4).is_some());
    assert!(read(file(4 * 3 * 2 - 1), 4).is_none());
    assert!(read(file(24), 0).is_none());
    // A pipe nobody writes to is not waited for.
    let (reader, _writer) = std::io::pipe().expect("a pipe");
    assert!(read(reader.into(), 4).is_none());
}

/// A file with no name, as a client makes its table in.
fn tempfile() -> std::fs::File {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let path = std::env::temp_dir().join(format!(
        "solium-gamma-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let file = std::fs::File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .expect("a file");
    std::fs::remove_file(&path).expect("unnamed");
    file
}

mod client;
