//! Telling a display what its pixels mean: the connector properties
//! `Colorspace`, `HDR_OUTPUT_METADATA` and `max bpc` (#248).
//!
//! **All in one commit, tried first.** A display told PQ and not BT.2020, or
//! the other way round, shows every colour wrong, so the properties go
//! together, in a commit the driver was first asked to test
//! (`tests::everything_is_set_in_one_commit_that_was_tried_first`,
//! `tests::a_refused_commit_leaves_the_display_as_it_was`).
//!
//! **Set while the connector is dark.** `tty::State::add_screen` lights a
//! connector that smithay has just taken off its CRTC, so this commit shows
//! nothing, and smithay's own test of the mode and the format, which follows,
//! is a test of them with HDR on. Its commits name none of these properties,
//! so they stand until [`lower`].
//!
//! **Taken back wherever the monitor stops being ours**: when it is lit
//! again without `hdr`, when it goes, when the session pauses or ends. What
//! another compositor left on is taken back the same way, since [`lower`]
//! reads what is set rather than remembering it
//! (`tests::lowering_reads_what_is_set_and_commits_only_a_difference`).

use std::io;

use smithay::reexports::drm::control::{
    AtomicCommitFlags, Device, atomic::AtomicModeReq, connector, property,
};

use super::metadata::SIZE;

const COLORSPACE: &str = "Colorspace";
const BT2020_RGB: &str = "BT2020_RGB";
const METADATA: &str = "HDR_OUTPUT_METADATA";
const DEPTH: &str = "max bpc";

/// One property of a connector: what it is, and what it may be.
#[derive(Clone, Debug)]
pub(crate) struct Property {
    pub(crate) name: String,
    pub(crate) handle: property::Handle,
    pub(crate) value: u64,
    pub(crate) takes: Takes,
}

#[derive(Clone, Debug)]
pub(crate) enum Takes {
    Names(Vec<(String, u64)>),
    Range(u64, u64),
    Else,
}

/// A connector, as far as this needs one. The kernel's is [`Kms`]; the
/// tests' refuses on request.
pub(crate) trait Connector {
    fn properties(&self) -> io::Result<Vec<Property>>;
    fn blob(&self, bytes: &[u8; SIZE]) -> io::Result<u64>;
    fn forget(&self, blob: u64);
    /// Set every one of `values`, or with `test` only ask whether it could.
    fn commit(&self, values: &[(property::Handle, u64)], test: bool) -> io::Result<()>;
}

/// A connector of a real GPU: the session's, or one `--probe` only reads.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Kms<'a, D> {
    pub(crate) device: &'a D,
    pub(crate) connector: connector::Handle,
}

impl<D: Device> Connector for Kms<'_, D> {
    fn properties(&self) -> io::Result<Vec<Property>> {
        let set = self.device.get_properties(self.connector)?;
        set.into_iter()
            .map(|(handle, value)| {
                let info = self.device.get_property(handle)?;
                let takes = match info.value_type() {
                    property::ValueType::Enum(names) => Takes::Names(
                        names
                            .values()
                            .1
                            .iter()
                            .map(|each| (each.name().to_string_lossy().into_owned(), each.value()))
                            .collect(),
                    ),
                    property::ValueType::UnsignedRange(low, high) => Takes::Range(low, high),
                    _ => Takes::Else,
                };
                Ok(Property {
                    name: info.name().to_string_lossy().into_owned(),
                    handle,
                    value,
                    takes,
                })
            })
            .collect()
    }

    fn blob(&self, bytes: &[u8; SIZE]) -> io::Result<u64> {
        self.device.create_property_blob(bytes).map(u64::from)
    }

    fn forget(&self, blob: u64) {
        if let Err(err) = self.device.destroy_property_blob(blob) {
            tracing::debug!(?err, "could not free an HDR metadata blob");
        }
    }

    fn commit(&self, values: &[(property::Handle, u64)], test: bool) -> io::Result<()> {
        let mut request = AtomicModeReq::new();
        for (handle, value) in values {
            request.add_raw_property(self.connector.into(), *handle, *value);
        }
        // Any of these may need the link trained again.
        let mut flags = AtomicCommitFlags::ALLOW_MODESET;
        if test {
            flags |= AtomicCommitFlags::TEST_ONLY;
        }
        self.device.atomic_commit(flags, request)
    }
}

/// What [`raise`] changed that has no default to go back to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Raised {
    /// `max bpc` as it was.
    depth: Option<u64>,
}

/// Set the connector up for `depth` bits a channel, and for PQ and BT.2020
/// when given the metadata that goes with them. Changes nothing when it
/// answers with an error.
///
/// `max bpc` is left alone where the driver has none, as NVIDIA's has not:
/// it picks the link's depth from the format by itself.
pub(crate) fn raise(
    connector: &impl Connector,
    metadata: Option<&[u8; SIZE]>,
    depth: u64,
) -> Result<Raised, String> {
    let properties = connector
        .properties()
        .map_err(|err| format!("its properties could not be read: {err}"))?;
    let named = |name: &str| properties.iter().find(|property| property.name == name);
    let mut raised = Raised::default();
    let mut values = Vec::with_capacity(3);
    if let Some(property) = named(DEPTH)
        && let Takes::Range(low, high) = property.takes
    {
        let wanted = depth.clamp(low, high.max(low));
        if property.value < wanted {
            values.push((property.handle, wanted));
            raised.depth = Some(property.value);
        }
    }
    let blob = match metadata {
        None => None,
        Some(bytes) => {
            let colorspace = named(COLORSPACE)
                .ok_or("its driver has no Colorspace property for this connector")?;
            let bt2020 = named_value(colorspace, BT2020_RGB)
                .ok_or("its driver offers no BT2020_RGB for this connector")?;
            let metadata = named(METADATA)
                .ok_or("its driver has no HDR_OUTPUT_METADATA property for this connector")?;
            let blob = connector
                .blob(bytes)
                .map_err(|err| format!("the driver took no HDR metadata: {err}"))?;
            values.push((colorspace.handle, bt2020));
            values.push((metadata.handle, blob));
            Some(blob)
        }
    };
    let set = if values.is_empty() {
        Ok(())
    } else {
        connector
            .commit(&values, true)
            .and_then(|()| connector.commit(&values, false))
    };
    // The kernel holds its own reference once the blob is set.
    if let Some(blob) = blob {
        connector.forget(blob);
    }
    set.map(|()| raised)
        .map_err(|err| format!("the driver refused it: {err}"))
}

/// Put the connector back to what a display expects that is told nothing:
/// the default colour space, no HDR metadata, and `max bpc` as it was.
/// Whether anything had to change.
pub(crate) fn lower(connector: &impl Connector, raised: Raised) -> io::Result<bool> {
    let values: Vec<_> = connector
        .properties()?
        .iter()
        .filter_map(|property| {
            let plain = match property.name.as_str() {
                COLORSPACE => named_value(property, "Default").unwrap_or(0),
                METADATA => 0,
                DEPTH => raised.depth?,
                _ => return None,
            };
            (property.value != plain).then_some((property.handle, plain))
        })
        .collect();
    if values.is_empty() {
        return Ok(false);
    }
    connector.commit(&values, false).map(|()| true)
}

/// What the display is told now, for `--probe`, which may ask it of a display
/// another compositor drives. `tests::the_probe_says_what_is_set`.
pub(crate) fn now(connector: &impl Connector) -> String {
    let Ok(properties) = connector.properties() else {
        return "told: its properties could not be read".to_owned();
    };
    let named = |name: &str| properties.iter().find(|property| property.name == name);
    let space = named(COLORSPACE).map_or("no such property", |property| match &property.takes {
        Takes::Names(names) => names
            .iter()
            .find(|(_, value)| *value == property.value)
            .map_or("unnamed", |(name, _)| name.as_str()),
        _ => "unnamed",
    });
    let metadata = match named(METADATA) {
        None => "no such property",
        Some(property) if property.value == 0 => "none",
        Some(_) => "set",
    };
    let depth = named(DEPTH).map_or_else(
        || "no such property".to_owned(),
        |property| property.value.to_string(),
    );
    format!("told: {COLORSPACE} {space}, {METADATA} {metadata}, {DEPTH} {depth}")
}

fn named_value(property: &Property, name: &str) -> Option<u64> {
    match &property.takes {
        Takes::Names(names) => names
            .iter()
            .find(|(each, _)| each == name)
            .map(|(_, value)| *value),
        _ => None,
    }
}

/// The monitor's EDID, as the kernel read it.
pub(crate) fn edid(device: &impl Device, connector: connector::Handle) -> Option<Vec<u8>> {
    let set = device.get_properties(connector).ok()?;
    set.into_iter().find_map(|(handle, value)| {
        let info = device.get_property(handle).ok()?;
        (info.name().to_bytes() == b"EDID" && value != 0)
            .then(|| device.get_property_blob(value).ok())
            .flatten()
    })
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;

    /// What one commit named, and whether it was a test.
    type Commit = (Vec<(u32, u64)>, bool);

    /// A connector that keeps what it is set to, and each commit it was
    /// asked for.
    struct Fake {
        properties: RefCell<Vec<Property>>,
        commits: RefCell<Vec<Commit>>,
        refuses_test: bool,
        refuses: bool,
        blobs: Cell<i32>,
    }

    fn handle(id: u32) -> property::Handle {
        smithay::reexports::drm::control::from_u32(id).expect("not zero")
    }

    const SPACE: u32 = 1;
    const HDR: u32 = 2;
    const BITS: u32 = 3;
    const BLOB: u64 = 77;

    fn fake(names: &[&str]) -> Fake {
        let all = [
            (
                COLORSPACE,
                SPACE,
                0,
                Takes::Names(vec![("Default".into(), 0), (BT2020_RGB.into(), 9)]),
            ),
            (METADATA, HDR, 0, Takes::Else),
            (DEPTH, BITS, 8, Takes::Range(6, 16)),
            ("DPMS", 4, 0, Takes::Else),
        ];
        Fake {
            properties: RefCell::new(
                all.into_iter()
                    .filter(|(name, ..)| names.contains(name))
                    .map(|(name, id, value, takes)| Property {
                        name: name.to_owned(),
                        handle: handle(id),
                        value,
                        takes,
                    })
                    .collect(),
            ),
            commits: RefCell::default(),
            refuses_test: false,
            refuses: false,
            blobs: Cell::new(0),
        }
    }

    const ALL: [&str; 4] = [COLORSPACE, METADATA, DEPTH, "DPMS"];

    impl Fake {
        fn values(&self) -> Vec<u64> {
            self.properties.borrow().iter().map(|p| p.value).collect()
        }
    }

    impl Connector for Fake {
        fn properties(&self) -> io::Result<Vec<Property>> {
            Ok(self.properties.borrow().clone())
        }
        fn blob(&self, _bytes: &[u8; SIZE]) -> io::Result<u64> {
            self.blobs.set(self.blobs.get() + 1);
            Ok(BLOB)
        }
        fn forget(&self, _blob: u64) {
            self.blobs.set(self.blobs.get() - 1);
        }
        fn commit(&self, values: &[(property::Handle, u64)], test: bool) -> io::Result<()> {
            let raw = values.iter().map(|(h, v)| (u32::from(*h), *v)).collect();
            self.commits.borrow_mut().push((raw, test));
            if (test && self.refuses_test) || (!test && self.refuses) {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            if !test {
                for property in self.properties.borrow_mut().iter_mut() {
                    if let Some((_, value)) = values.iter().find(|(h, _)| *h == property.handle) {
                        property.value = *value;
                    }
                }
            }
            Ok(())
        }
    }

    #[test]
    fn everything_is_set_in_one_commit_that_was_tried_first() {
        let connector = fake(&ALL);
        let raised = raise(&connector, Some(&[0; SIZE]), 10).expect("taken");
        let all = vec![(BITS, 10), (SPACE, 9), (HDR, BLOB)];
        assert_eq!(
            *connector.commits.borrow(),
            [(all.clone(), true), (all, false)]
        );
        assert_eq!(connector.blobs.get(), 0, "no blob is left behind");
        assert!(lower(&connector, raised).expect("taken"));
        assert_eq!(connector.values(), [0, 0, 8, 0], "as it was found");
    }

    #[test]
    fn the_probe_says_what_is_set() {
        let connector = fake(&[COLORSPACE, METADATA]);
        assert_eq!(
            now(&connector),
            "told: Colorspace Default, HDR_OUTPUT_METADATA none, max bpc no such property"
        );
        raise(&connector, Some(&[0; SIZE]), 10).expect("taken");
        assert!(now(&connector).contains("Colorspace BT2020_RGB, HDR_OUTPUT_METADATA set"));
    }

    #[test]
    fn a_refused_commit_leaves_the_display_as_it_was() {
        for (refuses_test, refuses, commits) in [(true, false, 1), (false, true, 2)] {
            let connector = Fake {
                refuses_test,
                refuses,
                ..fake(&ALL)
            };
            assert!(raise(&connector, Some(&[0; SIZE]), 10).is_err());
            assert_eq!(connector.commits.borrow().len(), commits);
            assert_eq!(connector.values(), [0, 0, 8, 0]);
            assert_eq!(connector.blobs.get(), 0);
        }
    }

    #[test]
    fn a_driver_without_the_properties_is_refused_by_name_and_never_asked() {
        for missing in [COLORSPACE, METADATA] {
            let have: Vec<_> = ALL.into_iter().filter(|name| *name != missing).collect();
            let connector = fake(&have);
            let why = raise(&connector, Some(&[0; SIZE]), 10).expect_err("half of it");
            assert!(why.contains(missing), "{why}");
            assert!(connector.commits.borrow().is_empty());
        }
    }

    /// NVIDIA's connectors, read on 615.71: no `max bpc`.
    #[test]
    fn a_driver_without_max_bpc_still_takes_hdr() {
        let connector = fake(&[COLORSPACE, METADATA, "DPMS"]);
        raise(&connector, Some(&[0; SIZE]), 10).expect("taken");
        assert_eq!(connector.values(), [9, BLOB, 0]);
    }

    #[test]
    fn ten_bits_alone_touch_nothing_of_the_colour() {
        let connector = fake(&ALL);
        let raised = raise(&connector, None, 10).expect("taken");
        assert_eq!(connector.values(), [0, 0, 10, 0]);
        lower(&connector, raised).expect("taken");
        assert_eq!(connector.values(), [0, 0, 8, 0]);
    }

    #[test]
    fn lowering_reads_what_is_set_and_commits_only_a_difference() {
        let connector = fake(&ALL);
        assert!(!lower(&connector, Raised::default()).expect("nothing to do"));
        assert!(connector.commits.borrow().is_empty());
        // As another compositor left it.
        connector.properties.borrow_mut()[0].value = 9;
        connector.properties.borrow_mut()[1].value = 5;
        assert!(lower(&connector, Raised::default()).expect("taken"));
        assert_eq!(connector.values(), [0, 0, 8, 0]);
    }
}
