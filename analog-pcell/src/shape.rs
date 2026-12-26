//! Deserialization for the object records and string enums in the JSON formats.

use serde::de::value::MapAccessDeserializer;
use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};
use std::{fmt, marker::PhantomData};

/// Let Serde decode the fields only after the deserializer sees an object.
/// Passing the map through directly preserves duplicate keys and error paths.
pub(crate) fn object<'de, T: Deserialize<'de>, D: Deserializer<'de>>(de: D) -> Result<T, D::Error> {
    struct ObjectVisitor<T>(PhantomData<T>);

    impl<'de, T: Deserialize<'de>> Visitor<'de> for ObjectVisitor<T> {
        type Value = T;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("an object")
        }

        fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
            T::deserialize(MapAccessDeserializer::new(map))
        }
    }

    de.deserialize_map(ObjectVisitor(PhantomData))
}

/// Declare the public fields once and let derive handle their defaults and
/// unknown-field policy inside the map visitor. A field's `serde` rule applies
/// to the reader; a `serialize` rule, written before it, to the writer.
macro_rules! json_object {
    (
        $(#[doc = $doc:literal])*
        #[derive($($derive:path),+)]
        $(#[serde($policy:ident)])?
        pub struct $name:ident {
            $(
                $(#[doc = $field_doc:literal])*
                $(#[serialize($($write:tt)*)])?
                $(#[serde($($rule:tt)*)])?
                pub $field:ident: $ty:ty,
            )*
        }
    ) => {
        $(#[doc = $doc])*
        #[derive($($derive),+)]
        pub struct $name {
            $(
                $(#[doc = $field_doc])*
                $(#[serde($($write)*)])?
                pub $field: $ty,
            )*
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
                #[derive(serde::Deserialize)]
                $(#[serde($policy)])?
                struct Fields {
                    $(
                        $(#[serde($($rule)*)])?
                        $field: $ty,
                    )*
                }

                let fields: Fields = $crate::shape::object(de)?;
                Ok(Self { $($field: fields.$field,)* })
            }
        }
    };
}
pub(crate) use json_object;

/// Each variant's JSON spelling is shared by the reader and writer.
macro_rules! string_enum {
    (
        $(#[$attr:meta])*
        pub enum $name:ident {
            $($(#[$variant_attr:meta])* $variant:ident => $spelling:literal,)*
        }
    ) => {
        $(#[$attr])*
        #[derive(serde::Serialize)]
        pub enum $name {
            $(
                $(#[$variant_attr])*
                #[serde(rename = $spelling)]
                $variant,
            )*
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
                let spelling = <String as serde::Deserialize>::deserialize(de)?;
                match spelling.as_str() {
                    $($spelling => Ok(Self::$variant),)*
                    other => Err(serde::de::Error::unknown_variant(other, &[$($spelling),*])),
                }
            }
        }
    };
}
pub(crate) use string_enum;

/// With `#[serde(default)]`, omission yields None and a present value must parse as T.
pub(crate) fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    de: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(de).map(Some)
}
