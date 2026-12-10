//! Opaque custom document properties, separate from runtime-only XLSX package content.

use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The XLSX pass-through allowance for a single custom-properties part, also applied to native
/// input and output. Copies and undo steps share the bytes.
pub const MAX_CUSTOM_PROPERTIES_BYTES: usize = 64 * 1024 * 1024;

/// Custom property XML is not interpreted: names, value types and unknown extensions survive.
#[derive(Clone, Debug, PartialEq)]
pub enum CustomProperties {
    Xml(Arc<[u8]>),
    /// Original properties or their package relationships are unsupported or incomplete.
    /// Pass-through may retain only some or none of the graph. Native save must refuse rather
    /// than certify absence; retaining the original file is necessary to avoid further loss.
    XlsxOnly,
}

fn decode(text: &str, limit: usize) -> Option<Arc<[u8]>> {
    // Bound encoded input too, before decoding whitespace-heavy or otherwise hostile input.
    if text.len() > limit.div_ceil(3) * 4 {
        return None;
    }
    crate::b64::decode_limited(text, limit).map(Arc::from)
}

impl Serialize for CustomProperties {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Xml(data) if data.len() <= MAX_CUSTOM_PROPERTIES_BYTES => serializer.serialize_str(&crate::b64::encode(data)),
            Self::Xml(_) => Err(serde::ser::Error::custom("custom document properties exceed the native size limit")),
            Self::XlsxOnly => Err(serde::ser::Error::custom(
                "native save cannot confirm that custom document properties are complete; keep the original file because its properties or package relationships are unsupported or incomplete",
            )),
        }
    }
}

impl<'de> Deserialize<'de> for CustomProperties {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        decode(&text, MAX_CUSTOM_PROPERTIES_BYTES)
            .map(Self::Xml)
            .ok_or_else(|| serde::de::Error::custom("invalid or oversized custom document properties base64"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_payload_is_bounded_and_optional() {
        let old = r#"{"title":"T","subject":"","author":"","company":"C","keywords":"","description":""}"#;
        let props: crate::DocProps = serde_json::from_str(old).unwrap();
        assert!(props.custom_properties.is_none());
        assert_eq!(serde_json::to_string(&props).unwrap(), old);
        assert_eq!(decode("AQID", 3).unwrap().as_ref(), &[1, 2, 3]);
        assert!(decode("AQID", 2).is_none(), "decoded bound, even when encoded length fits");
        assert!(decode("AQID    ", 3).is_none(), "encoded bound");
        assert!(serde_json::from_str::<CustomProperties>(r#""!""#).is_err());
        let value = CustomProperties::Xml(Arc::from(&b"opaque XML"[..]));
        let json = serde_json::to_vec(&value).unwrap();
        assert_eq!(serde_json::from_slice::<CustomProperties>(&json).unwrap(), value);
        assert!(serde_json::to_vec(&CustomProperties::XlsxOnly).is_err());
    }
}
