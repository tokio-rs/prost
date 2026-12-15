use alloc::string::String;
use core::fmt;

/// Converts between a Protobuf string and a custom Rust field type.
///
/// The adapter must preserve the string value for each successful conversion.
/// It may reject a string during decoding. Protobuf string encoding and field
/// presence are handled by Prost.
pub trait StringAdapter {
    /// The Rust type stored in the generated message.
    ///
    /// For an implicit-presence string field this type must implement
    /// `Default`, and its default value must encode as the empty string.
    type Value;

    /// The error returned when a string cannot be represented by this adapter.
    type Error: fmt::Display;

    /// Convert a decoded UTF-8 string into the Rust field type.
    fn from_string(value: String) -> Result<Self::Value, Self::Error>;

    /// Borrow the string to encode.
    fn as_str(value: &Self::Value) -> &str;
}
