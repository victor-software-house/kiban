//! Shared typed overlay helpers for config structs.

use std::{collections::BTreeMap, fmt, marker::PhantomData};

use serde::{
    Deserialize, Deserializer, Serialize,
    de::{DeserializeOwned, Error as DeError, IgnoredAny, MapAccess, SeqAccess, Visitor},
};
use serde_json::Value;

use crate::error::KibanError;

/// Decodes a JSON override payload into a strict typed patch struct.
///
/// Maps `serde(deny_unknown_fields)` unknown-field failures into
/// [`KibanError::UnknownOption`] and all other decode failures into
/// [`KibanError::Parse`].
///
/// # Errors
///
/// Returns [`KibanError::UnknownOption`] on unrecognized keys or
/// [`KibanError::Parse`] on type and shape mismatches.
pub fn decode_json_override<T: DeserializeOwned>(
    section: &str,
    val: &Value,
) -> Result<T, KibanError> {
    serde_json::from_value(val.clone()).map_err(|err| {
        let msg = err.to_string();
        if let Some(rest) = msg.strip_prefix("unknown field `")
            && let Some((key, _)) = rest.split_once('`')
        {
            return KibanError::unknown_option(section, key);
        }
        KibanError::parse(format!("{section} override"), err)
    })
}

/// Reads a JSON array or empty Luau table (`{}`) into a `Vec<T>`.
///
/// Rejects non-empty objects.
///
/// # Errors
///
/// Returns a decode error if the value is not a list or empty object.
pub(crate) fn deserialize_luau_vec<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct LuauVecVisitor<T>(PhantomData<T>);

    impl<'de, T: Deserialize<'de>> Visitor<'de> for LuauVecVisitor<T> {
        type Value = Vec<T>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a sequence or empty Luau table")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut items = Vec::new();
            while let Some(entry) = seq.next_element()? {
                items.push(entry);
            }
            Ok(items)
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            if let Some((key, _)) = map.next_entry::<String, IgnoredAny>()? {
                return Err(DeError::custom(format!(
                    "expected list, found table with key `{key}`"
                )));
            }
            Ok(Vec::new())
        }
    }

    deserializer.deserialize_any(LuauVecVisitor(PhantomData))
}
/// Reads `null`, a JSON array, or an empty Luau table (`{}`) into
/// `Option<Vec<T>>`.
///
/// # Errors
///
/// Returns a decode error if a non-null value is not a list or empty object.
pub(crate) fn deserialize_optional_luau_vec<'de, D, T>(
    deserializer: D,
) -> Result<Option<Vec<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    #[derive(Deserialize)]
    #[serde(transparent, bound(deserialize = "T: Deserialize<'de>"))]
    struct Wrapper<T>(#[serde(deserialize_with = "deserialize_luau_vec")] Vec<T>);

    Option::<Wrapper<T>>::deserialize(deserializer).map(|opt| opt.map(|wrapper| wrapper.0))
}

/// Combines one field from an overlay into a base value with no `if` chains.
pub trait MergeField<O> {
    /// Applies `overlay` onto `self` and returns the new value.
    #[must_use]
    fn merge_field(self, overlay: O) -> Self;
}

impl<T> MergeField<Option<T>> for T {
    fn merge_field(self, overlay: Option<T>) -> Self {
        overlay.unwrap_or(self)
    }
}

impl<T> MergeField<Self> for Option<T> {
    fn merge_field(self, overlay: Self) -> Self {
        overlay.or(self)
    }
}

/// Map wrapper whose overlay merges keys instead of replacing the map.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MergedMap<V>(pub BTreeMap<String, V>);

impl<V> Default for MergedMap<V> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<V> MergeField<Option<BTreeMap<String, V>>> for MergedMap<V> {
    fn merge_field(mut self, overlay: Option<BTreeMap<String, V>>) -> Self {
        if let Some(extra) = overlay {
            self.0.extend(extra);
        }
        self
    }
}

/// Builds a config struct and its strict partial overlay from one field list.
#[macro_export]
macro_rules! define_overlay_struct {
    (
        $(#[$meta:meta])*
        pub struct $name:ident / $overlay:ident {
            $(
                $(#[$fmeta:meta])*
                pub $field:ident : $ty:ty => $overlay_ty:ty = $default:expr,
            )*
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
        #[serde(default, deny_unknown_fields)]
        pub struct $name {
            $(
                $(#[$fmeta])*
                pub $field: $ty,
            )*
        }

        impl Default for $name {
            fn default() -> Self {
                Self {
                    $( $field: $default, )*
                }
            }
        }

        /// Strict partial overlay with optional override fields.
        #[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
        #[serde(default, deny_unknown_fields)]
        pub struct $overlay {
            $(
                $(#[$fmeta])*
                #[serde(skip_serializing_if = "Option::is_none")]
                pub $field: Option<$overlay_ty>,
            )*
        }

        impl $name {
            /// Applies a typed partial overlay over `self`.
            #[must_use]
            pub fn with_overlay(self, overlay: $overlay) -> Self {
                Self {
                    $(
                        $field: $crate::plan::MergeField::merge_field(self.$field, overlay.$field),
                    )*
                }
            }
        }

        impl $crate::plan::MergeField<Option<$overlay>> for $name {
            fn merge_field(self, overlay: Option<$overlay>) -> Self {
                match overlay {
                    Some(ov) => self.with_overlay(ov),
                    None => self,
                }
            }
        }

        impl $overlay {
            /// Composes two partial overlays (`next` wins over `self`).
            #[must_use]
            pub fn compose(self, next: Self) -> Self {
                Self {
                    $( $field: next.$field.or(self.$field), )*
                }
            }
        }
    };
}
