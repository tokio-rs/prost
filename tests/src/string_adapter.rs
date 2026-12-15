use alloc::string::{String, ToString};
use alloc::vec;
use prost::{Message, StringAdapter};

include!(concat!(env!("OUT_DIR"), "/string_adapter.rs"));

#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct Label(String);

pub struct LabelAdapter;

impl StringAdapter for LabelAdapter {
    type Value = Label;
    type Error = &'static str;

    fn from_string(value: String) -> Result<Label, Self::Error> {
        if value.contains('\n') {
            return Err("expected a single-line label");
        }
        Ok(Label(value))
    }

    fn as_str(value: &Label) -> &str {
        &value.0
    }
}

#[test]
fn preserves_string_wire_format_and_presence() {
    for label in [None, Some(""), Some("example"), Some("café")] {
        let category = label.unwrap_or("");
        let legacy = Legacy {
            label: label.map(String::from),
            category: String::from(category),
            tags: vec![String::from(""), String::from("example")],
        };
        let mut adapted = Adapted {
            label: label.map(|value| Label(String::from(value))),
            category: Label(String::from(category)),
            tags: vec![Label(String::from("")), Label(String::from("example"))],
        };
        let bytes = legacy.encode_to_vec();

        assert_eq!(adapted.encoded_len(), bytes.len());
        assert_eq!(adapted.encode_to_vec(), bytes);
        assert_eq!(Adapted::decode(bytes.as_slice()).unwrap(), adapted);
        assert_eq!(
            Legacy::decode(adapted.encode_to_vec().as_slice()).unwrap(),
            legacy
        );
        adapted.clear();
        assert_eq!(adapted, Adapted::default());
    }
}

#[test]
fn rejects_conversion_errors_after_utf8_validation() {
    let legacy = Legacy {
        label: Some(String::from("first\nsecond")),
        ..Legacy::default()
    };
    let error = Adapted::decode(legacy.encode_to_vec().as_slice()).unwrap_err();
    assert!(error.to_string().contains("Adapted.label"));
    assert!(error.to_string().contains("expected a single-line label"));

    let error = Adapted::decode(&[0x0a, 0x01, 0xff][..]).unwrap_err();
    assert!(error.to_string().contains("UTF-8"));
}
