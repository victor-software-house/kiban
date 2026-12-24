//! Shared typed overlay helpers for config structs.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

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
