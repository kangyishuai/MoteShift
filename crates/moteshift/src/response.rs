//! Reject ambiguous JSON before selecting any identity, status or receipt.
//! serde_json bounds nesting. Transport readers also limit response sizes.
use serde::de::{Deserialize, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};
use std::fmt;

struct Unique(Value);
struct Object;

impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(Object)
    }
}
impl<'de> Visitor<'de> for Object {
    type Value = Unique;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("unambiguous JSON")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut fields: A) -> Result<Unique, A::Error> {
        let mut map = Map::new();
        while let Some(key) = fields.next_key::<String>()? {
            if map.contains_key(&key) {
                return Err(A::Error::custom("ambiguous field"));
            }
            map.insert(key, fields.next_value::<Unique>()?.0);
        }
        Ok(Unique(Value::Object(map)))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Unique, A::Error> {
        let mut items = Vec::new();
        while let Some(v) = seq.next_element::<Unique>()? {
            items.push(v.0);
        }
        Ok(Unique(Value::Array(items)))
    }
    fn visit_bool<E: Error>(self, v: bool) -> Result<Unique, E> {
        Ok(Unique(Value::Bool(v)))
    }
    fn visit_i64<E: Error>(self, v: i64) -> Result<Unique, E> {
        Ok(Unique(v.into()))
    }
    fn visit_u64<E: Error>(self, v: u64) -> Result<Unique, E> {
        Ok(Unique(v.into()))
    }
    fn visit_f64<E: Error>(self, v: f64) -> Result<Unique, E> {
        serde_json::Number::from_f64(v)
            .map(|n| Unique(Value::Number(n)))
            .ok_or_else(|| E::custom("invalid number"))
    }
    fn visit_str<E: Error>(self, v: &str) -> Result<Unique, E> {
        Ok(Unique(v.into()))
    }
    fn visit_unit<E: Error>(self) -> Result<Unique, E> {
        Ok(Unique(Value::Null))
    }
}

pub(crate) fn value(bytes: &[u8]) -> Option<Value> {
    serde_json::from_slice::<Unique>(bytes).ok().map(|v| v.0)
}
pub(crate) fn parse(bytes: &[u8]) -> Option<Value> {
    value(bytes).filter(Value::is_object)
}

#[cfg(test)]
mod tests {
    use super::parse;
    #[test]
    fn raw_and_escaped_duplicates_are_rejected_in_nested_objects() {
        for bytes in [
            br#"{"id":5,"id":6,"result":{}}"#.as_slice(),
            br#"{"id":1,"result":{"data":[{"id":"B","\u0069d":"A"}]}}"#,
            br#"{"status":"inProgress","status":"completed"}"#,
            br#"{"id":1}{}"#,
            br#"[]"#,
        ] {
            assert!(parse(bytes).is_none());
        }
        let valid = br#"{"result":[-10,0,1.5,true,null,"hi",{"id":1},{"id":2}]}"#;
        assert_eq!(parse(valid), serde_json::from_slice(valid).ok());
    }
}
