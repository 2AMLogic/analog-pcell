//! JSON shape rules that derived deserializers do not enforce.
//!
//! A derived struct also accepts a positional array, and a derived unit enum
//! also accepts `{"name": null}`. These helpers accept only the object and the
//! string that `docs/formats.md` defines.

use std::fmt;
use std::marker::PhantomData;

use serde::de::value::{MapAccessDeserializer, StringDeserializer};
use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};

/// A record that must be a JSON object.
pub(crate) struct Object<T>(pub(crate) T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct ObjectVisitor<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for ObjectVisitor<T> {
            type Value = Object<T>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object")
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(Object)
            }
        }

        de.deserialize_map(ObjectVisitor(PhantomData))
    }
}

/// A unit enum that must be a JSON string.
struct StringEnum<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for StringEnum<T> {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        let name = String::deserialize(de)?;
        T::deserialize(StringDeserializer::new(name)).map(StringEnum)
    }
}

pub(crate) fn object<'de, D: Deserializer<'de>, T: Deserialize<'de>>(de: D) -> Result<T, D::Error> {
    Object::deserialize(de).map(|o| o.0)
}

pub(crate) fn objects<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    de: D,
) -> Result<Vec<T>, D::Error> {
    let items = Vec::<Object<T>>::deserialize(de)?;
    Ok(items.into_iter().map(|o| o.0).collect())
}

pub(crate) fn string_enum<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    de: D,
) -> Result<T, D::Error> {
    StringEnum::deserialize(de).map(|e| e.0)
}

pub(crate) fn string_enum_option<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    de: D,
) -> Result<Option<T>, D::Error> {
    let value = Option::<StringEnum<T>>::deserialize(de)?;
    Ok(value.map(|e| e.0))
}
