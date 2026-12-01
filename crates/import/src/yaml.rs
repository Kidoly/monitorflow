//! YAML read with a bound on what its aliases expand to. The parser
//! limits how many times aliases are followed, but one alias stands for a
//! whole anchored list: a few megabytes of YAML can stand for a thousand
//! billion values, which would fill the server's memory. A first pass
//! counts the values without keeping them and refuses a document that
//! holds more than its size allows; the real reading follows.

use std::cell::Cell;
use std::fmt;

use serde::de::{self, DeserializeOwned, DeserializeSeed, Deserializer, Visitor};

/// Values a document may hold beyond one per byte of its text: room for
/// anchors a small configuration reuses.
const EXTRA_VALUES: usize = 1_000_000;

/// `text` read as YAML into `T`, as `serde_norway::from_str` reads it,
/// unless its aliases make it hold more values than [`limit`] allows.
pub fn from_str<T: DeserializeOwned>(text: &str) -> Result<T, String> {
    check(text)?;
    serde_norway::from_str(text).map_err(|e| e.to_string())
}

/// How many values `text` may hold.
fn limit(text: &str) -> usize {
    text.len().saturating_add(EXTRA_VALUES)
}

/// Refuses `text` when it holds more values than [`limit`]; anything else
/// wrong with it is left for the real reading to say.
fn check(text: &str) -> Result<(), String> {
    let count = Count {
        left: &Cell::new(limit(text)),
        over: &Cell::new(false),
    };
    let over = count.over;
    // The first pass only counts: its own errors are the reading's.
    let _ = count.deserialize(serde_norway::Deserializer::from_str(text));
    if over.get() {
        return Err(format!(
            "its aliases repeat it to more than {} values",
            limit(text)
        ));
    }
    Ok(())
}

/// Counts the values of a document down from `left`, and stops with an
/// error once none is left, setting `over`.
#[derive(Clone, Copy)]
struct Count<'a> {
    left: &'a Cell<usize>,
    over: &'a Cell<bool>,
}

impl Count<'_> {
    fn value<E: de::Error>(self) -> Result<(), E> {
        match self.left.get().checked_sub(1) {
            Some(left) => {
                self.left.set(left);
                Ok(())
            }
            None => {
                self.over.set(true);
                Err(E::custom("too many values"))
            }
        }
    }
}

impl<'de> DeserializeSeed<'de> for Count<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Count<'_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any YAML value")
    }

    fn visit_bool<E: de::Error>(self, _: bool) -> Result<(), E> {
        self.value()
    }

    fn visit_i64<E: de::Error>(self, _: i64) -> Result<(), E> {
        self.value()
    }

    fn visit_i128<E: de::Error>(self, _: i128) -> Result<(), E> {
        self.value()
    }

    fn visit_u64<E: de::Error>(self, _: u64) -> Result<(), E> {
        self.value()
    }

    fn visit_u128<E: de::Error>(self, _: u128) -> Result<(), E> {
        self.value()
    }

    fn visit_f64<E: de::Error>(self, _: f64) -> Result<(), E> {
        self.value()
    }

    fn visit_str<E: de::Error>(self, _: &str) -> Result<(), E> {
        self.value()
    }

    fn visit_bytes<E: de::Error>(self, _: &[u8]) -> Result<(), E> {
        self.value()
    }

    fn visit_none<E: de::Error>(self) -> Result<(), E> {
        self.value()
    }

    fn visit_unit<E: de::Error>(self) -> Result<(), E> {
        self.value()
    }

    fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        self.value()?;
        self.deserialize(deserializer)
    }

    fn visit_newtype_struct<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        self.value()?;
        self.deserialize(deserializer)
    }

    fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        self.value()?;
        while seq.next_element_seed(self)?.is_some() {}
        Ok(())
    }

    fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        self.value()?;
        while map.next_key_seed(self)?.is_some() {
            map.next_value_seed(self)?;
        }
        Ok(())
    }

    /// A tagged value, `!tag value`.
    fn visit_enum<A: de::EnumAccess<'de>>(self, data: A) -> Result<(), A::Error> {
        self.value()?;
        let ((), variant) = data.variant_seed(self)?;
        de::VariantAccess::newtype_variant_seed(variant, self)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use super::*;

    #[test]
    fn documents_read_as_serde_norway_reads_them() {
        let text = "a: &x [1, 2]\nb: *x\nport: 9100\n";
        let value: Value = from_str(text).unwrap();
        assert_eq!(value, json!({"a": [1, 2], "b": [1, 2], "port": 9100}));
        #[derive(serde::Deserialize, Debug, PartialEq)]
        struct Typed {
            port: String,
        }
        // A number read into a string, as the parser does.
        assert_eq!(
            from_str::<Typed>("port: 9100").unwrap(),
            Typed {
                port: "9100".into()
            }
        );
        let error = from_str::<Value>("a: [").unwrap_err();
        assert_eq!(
            error,
            serde_norway::from_str::<Value>("a: [")
                .unwrap_err()
                .to_string()
        );
        // A tagged value is counted, then read as the parser reads it.
        let tagged: serde_norway::Value = from_str("!tag {a: 1}").unwrap();
        let direct: serde_norway::Value = serde_norway::from_str("!tag {a: 1}").unwrap();
        assert_eq!(tagged, direct);
    }

    /// One alias per item of a list of aliases to a long list: a few
    /// hundred kilobytes that stand for a hundred million values.
    #[test]
    fn aliases_cannot_expand_a_document_past_its_size() {
        let long = vec!["x"; 10_000].join(",");
        let aliases = vec!["*a"; 10_000].join(",");
        let text = format!("a: &a [{long}]\nb: [{aliases}]\n");
        let started = std::time::Instant::now();
        let error = from_str::<Value>(&text).unwrap_err();
        assert!(error.contains("aliases"), "{error}");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(20),
            "{:?}",
            started.elapsed()
        );
    }
}
