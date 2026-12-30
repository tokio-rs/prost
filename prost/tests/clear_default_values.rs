#![cfg(feature = "derive")]

use prost::alloc::{string::String, vec::Vec};
use prost::bytes::Bytes;
use prost::Message;

#[derive(Clone, PartialEq, Message)]
struct DefaultStringBytes {
    #[prost(int32, tag = "1", default = "42")]
    int32: i32,

    #[prost(string, tag = "2", default = "forty two")]
    plain_string: String,

    #[prost(bytes = "vec", tag = "3", default = "b\"foo\\x00bar\"")]
    plain_bytes_vec: Vec<u8>,

    #[prost(bytes = "bytes", tag = "4", default = "b\"baz\\xffqux\"")]
    plain_bytes_buf: Bytes,

    #[prost(string, required, tag = "5", default = "required default")]
    required_string: String,

    #[prost(bytes = "vec", required, tag = "6", default = "b\"req-vec\"")]
    required_bytes_vec: Vec<u8>,

    #[prost(bytes = "bytes", required, tag = "7", default = "b\"req-buf\"")]
    required_bytes_buf: Bytes,

    #[prost(string, tag = "8")]
    empty_string: String,

    #[prost(bytes = "vec", tag = "9")]
    empty_bytes_vec: Vec<u8>,

    #[prost(bytes = "bytes", tag = "10")]
    empty_bytes_buf: Bytes,

    #[prost(string, optional, tag = "11", default = "opt default")]
    optional_string: Option<String>,
}

#[derive(Clone, PartialEq, Message)]
struct PlainDefaultOnly {
    #[prost(string, tag = "1", default = "forty two")]
    plain_string: String,

    #[prost(bytes = "vec", tag = "2", default = "b\"foo\\x00bar\"")]
    plain_bytes_vec: Vec<u8>,

    #[prost(bytes = "bytes", tag = "3", default = "b\"baz\\xffqux\"")]
    plain_bytes_buf: Bytes,
}

#[test]
fn clear_resets_custom_string_and_bytes_defaults() {
    let mut msg = DefaultStringBytes {
        int32: 99,
        plain_string: String::from("modified plain string with extra capacity"),
        plain_bytes_vec: b"modified plain vec with extra capacity".to_vec(),
        plain_bytes_buf: Bytes::from_static(b"modified plain buf"),
        required_string: String::from("modified required"),
        required_bytes_vec: b"modified req vec".to_vec(),
        required_bytes_buf: Bytes::from_static(b"modified req buf"),
        empty_string: String::from("non-empty"),
        empty_bytes_vec: b"non-empty".to_vec(),
        empty_bytes_buf: Bytes::from_static(b"non-empty"),
        optional_string: Some(String::from("override")),
    };

    let string_cap = msg.plain_string.capacity();
    let vec_cap = msg.plain_bytes_vec.capacity();

    msg.clear();

    assert_eq!(msg, DefaultStringBytes::default());
    assert_eq!(msg.int32, 42);
    assert_eq!(msg.plain_string, "forty two");
    assert_eq!(msg.plain_bytes_vec, b"foo\0bar");
    assert_eq!(msg.plain_bytes_buf.as_ref(), b"baz\xffqux");
    assert_eq!(msg.required_string, "required default");
    assert_eq!(msg.required_bytes_vec, b"req-vec");
    assert_eq!(msg.required_bytes_buf.as_ref(), b"req-buf");
    assert!(msg.empty_string.is_empty());
    assert!(msg.empty_bytes_vec.is_empty());
    assert!(msg.empty_bytes_buf.is_empty());
    assert_eq!(msg.optional_string, None);
    assert_eq!(msg.optional_string(), "opt default");

    // Existing String / Vec<u8> buffers are cleared and reused in place.
    assert!(msg.plain_string.capacity() >= string_cap);
    assert!(msg.plain_bytes_vec.capacity() >= vec_cap);
}

#[test]
fn clear_restores_zero_encoded_len_for_plain_defaults() {
    let mut msg = PlainDefaultOnly {
        plain_string: String::from("changed"),
        plain_bytes_vec: b"changed".to_vec(),
        plain_bytes_buf: Bytes::from_static(b"changed"),
    };

    msg.clear();

    assert_eq!(msg, PlainDefaultOnly::default());
    assert_eq!(msg.encoded_len(), 0);
    assert!(msg.encode_to_vec().is_empty());
}

mod custom_prost_reexport {
    pub use ::prost as my_prost;
}

#[derive(Clone, PartialEq, Message)]
#[prost(prost_path = "custom_prost_reexport::my_prost")]
struct CustomProstPathDefaultBytes {
    #[prost(bytes = "bytes", tag = "1", default = "b\"custom\"")]
    payload: Bytes,
}

#[test]
fn clear_respects_custom_prost_path_for_bytes_default() {
    let mut msg = CustomProstPathDefaultBytes {
        payload: Bytes::from_static(b"changed"),
    };

    msg.clear();

    assert_eq!(msg, CustomProstPathDefaultBytes::default());
    assert_eq!(msg.payload.as_ref(), b"custom");
}
