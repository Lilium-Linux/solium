//! What a system service's objects say, kept as they said it: the one piece
//! of state a service's rules read.

use std::collections::{BTreeMap, HashMap};

use zbus::zvariant::{OwnedValue, Value};

/// One interface's properties, by name.
pub(crate) type Props = HashMap<String, OwnedValue>;

/// A service's objects by path, each with the properties of the interfaces
/// it is followed by.
#[derive(Debug, Default)]
pub(crate) struct Tree {
    pub(crate) objects: BTreeMap<String, BTreeMap<String, Props>>,
}

impl Tree {
    /// Every object that has `interface`, in the order of their paths.
    pub(crate) fn with<'a>(
        &'a self,
        interface: &'a str,
    ) -> impl Iterator<Item = (&'a str, At<'a>)> {
        self.objects.iter().filter_map(move |(path, interfaces)| {
            Some((path.as_str(), At(interfaces.get(interface)))).filter(|(_, at)| at.0.is_some())
        })
    }

    pub(crate) fn at(&self, path: &str, interface: &str) -> At<'_> {
        At(self
            .objects
            .get(path)
            .and_then(|interfaces| interfaces.get(interface)))
    }

    /// An interface read whole: what it had before and no longer says is gone.
    pub(crate) fn put(&mut self, path: &str, interface: &str, props: Props) {
        self.objects
            .entry(path.to_owned())
            .or_default()
            .insert(interface.to_owned(), props);
    }

    /// Changed values over the ones held. False for an object or interface
    /// that is not held.
    pub(crate) fn merge(&mut self, path: &str, interface: &str, changed: Props) -> bool {
        let Some(held) = self
            .objects
            .get_mut(path)
            .and_then(|interfaces| interfaces.get_mut(interface))
        else {
            return false;
        };
        held.extend(changed);
        true
    }

    pub(crate) fn drop_interface(&mut self, path: &str, interface: &str) {
        if let Some(interfaces) = self.objects.get_mut(path) {
            interfaces.remove(interface);
            if interfaces.is_empty() {
                self.objects.remove(path);
            }
        }
    }
}

/// One object's properties, or none of them: a value that is not there, or
/// is of another kind, reads as the empty one of its kind.
#[derive(Clone, Copy, Debug)]
pub(crate) struct At<'a>(pub(crate) Option<&'a Props>);

impl<'a> At<'a> {
    pub(crate) fn exists(&self) -> bool {
        self.0.is_some()
    }

    pub(crate) fn value(&self, name: &str) -> Option<&'a Value<'static>> {
        self.0
            .and_then(|props| props.get(name))
            .map(|value| unwrap(value))
    }

    pub(crate) fn text(&self, name: &str) -> &'a str {
        self.value(name).map_or("", as_str)
    }

    pub(crate) fn flag(&self, name: &str) -> bool {
        matches!(self.value(name), Some(Value::Bool(true)))
    }

    pub(crate) fn number(&self, name: &str) -> Option<f64> {
        self.value(name).and_then(number)
    }

    /// A count or a code; 0 when it is not there.
    pub(crate) fn code(&self, name: &str) -> u32 {
        self.number(name)
            .filter(|n| (0.0..=f64::from(u32::MAX)).contains(n))
            .map_or(0, |n| n as u32)
    }

    pub(crate) fn bytes(&self, name: &str) -> Vec<u8> {
        self.value(name).map(bytes).unwrap_or_default()
    }

    /// The paths or words of a list.
    pub(crate) fn list(&self, name: &str) -> Vec<&'a str> {
        match self.value(name) {
            Some(Value::Array(items)) => items.iter().map(|item| as_str(unwrap(item))).collect(),
            _ => Vec::new(),
        }
    }
}

/// A value out of the variants it may be wrapped in.
pub(crate) fn unwrap<'v, 'a>(mut value: &'v Value<'a>) -> &'v Value<'a> {
    while let Value::Value(inner) = value {
        value = inner;
    }
    value
}

pub(crate) fn as_str<'v>(value: &'v Value<'_>) -> &'v str {
    match value {
        Value::Str(text) => text.as_str(),
        Value::ObjectPath(path) => path.as_str(),
        _ => "",
    }
}

pub(crate) fn number(value: &Value<'_>) -> Option<f64> {
    match value {
        Value::U8(n) => Some(f64::from(*n)),
        Value::I16(n) => Some(f64::from(*n)),
        Value::U16(n) => Some(f64::from(*n)),
        Value::I32(n) => Some(f64::from(*n)),
        Value::U32(n) => Some(f64::from(*n)),
        Value::I64(n) => Some(*n as f64),
        Value::U64(n) => Some(*n as f64),
        Value::F64(n) if n.is_finite() => Some(*n),
        _ => None,
    }
}

pub(crate) fn bytes(value: &Value<'_>) -> Vec<u8> {
    match value {
        Value::Array(items) => items
            .iter()
            .filter_map(|item| match unwrap(item) {
                Value::U8(byte) => Some(*byte),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// One dictionary's entries, by their text keys.
pub(crate) fn entries<'v>(value: &'v Value<'_>) -> Vec<(&'v str, &'v Value<'v>)> {
    match value {
        Value::Dict(dict) => dict
            .iter()
            .map(|(key, value)| (as_str(unwrap(key)), unwrap(value)))
            .collect(),
        _ => Vec::new(),
    }
}
