use core::cmp::min;
use core::num::NonZeroU64;

use ::bytes::{Buf, BufMut};

use crate::{error::DecodeErrorKind, DecodeError};

/// Continuation-bit masks for bytes `0..8` of a 64-bit LEB128 varint, indexed by
/// encoded length (`1..=10`; entries `0` and `11..=15` pad to 16 so `len & 15`
/// needs no bounds check). For length `L`, byte `k < 8` gets bit 7 (`0x80`) set
/// iff `k + 1 < L`: `CONT_MASK[L] = sum_{k=0}^{min(L-1, 8)-1} (0x80 << (8*k))`.
const VARINT_CONT_MASK: [u64; 16] = [
    0x0000_0000_0000_0000, // unused (0)
    0x0000_0000_0000_0000, // 1 byte
    0x0000_0000_0000_0080, // 2 bytes
    0x0000_0000_0000_8080, // 3 bytes
    0x0000_0000_0080_8080, // 4 bytes
    0x0000_0000_8080_8080, // 5 bytes
    0x0000_0080_8080_8080, // 6 bytes
    0x0000_8080_8080_8080, // 7 bytes
    0x0080_8080_8080_8080, // 8 bytes
    0x8080_8080_8080_8080, // 9 bytes
    0x8080_8080_8080_8080, // 10 bytes
    0x8080_8080_8080_8080, // unused (11..=15)
    0x8080_8080_8080_8080,
    0x8080_8080_8080_8080,
    0x8080_8080_8080_8080,
    0x8080_8080_8080_8080,
];

/// Encodes an integer value into LEB128 variable length format, and writes it to the buffer.
/// The buffer must have enough remaining space (maximum 10 bytes).
#[inline]
pub fn encode_varint(value: u64, buf: &mut impl BufMut) {
    // Fast path for single-byte varints (common tags and small integers).
    if value < 0x80 {
        buf.put_u8(value as u8);
        return;
    }

    let len = encoded_len_varint(value);

    // Spread bits 0..56 (eight 7-bit groups) into bytes 0..8 (bit 7 of each byte = 0):
    //   Stage 1: two 28-bit halves placed at bit offsets 0 and 32.
    //   Stage 2: four 14-bit quarters placed at bit offsets 0, 16, 32, 48.
    //   Stage 3: eight 7-bit groups placed at bit offsets 0, 8, 16, ..., 56.
    let lo28 = value & 0x0FFF_FFFF;
    let hi28 = (value >> 28) & 0x0FFF_FFFF;
    let t1 = lo28 | (hi28 << 32);
    let a2 = t1 & 0x0000_3FFF_0000_3FFF;
    let t2 = a2 | ((t1 ^ a2) << 2);
    let a3 = t2 & 0x007F_007F_007F_007F;
    let t3 = a3 | ((t2 ^ a3) << 1);

    let lo = (t3 | VARINT_CONT_MASK[len & 15]).to_le_bytes();
    // For 9-byte varints (value < 2^63), bit 63 is 0 so `value >> 56` has bit 7 clear.
    // For 10-byte varints (value >= 2^63), bit 63 is 1 so `value >> 56` already has
    // continuation bit 0x80 set and `value >> 63` is 1.
    let hi = [(value >> 56) as u8, (value >> 63) as u8];

    let chunk = buf.chunk_mut();
    if chunk.len() >= 10 {
        chunk[..8].copy_from_slice(&lo);
        chunk[8..10].copy_from_slice(&hi);
        // SAFETY: `chunk.len() >= 10`, all 10 bytes in `chunk[..10]` were just initialized,
        // and `encoded_len_varint` returns `len` in `1..=10`.
        unsafe { buf.advance_mut(len) };
    } else {
        let out = [
            lo[0], lo[1], lo[2], lo[3], lo[4], lo[5], lo[6], lo[7], hi[0], hi[1],
        ];
        buf.put_slice(&out[..len]);
    }
}

/// Returns the encoded length of the value in LEB128 variable length format.
/// The returned value will be between 1 and 10, inclusive.
#[inline]
pub const fn encoded_len_varint(value: u64) -> usize {
    // Based on [VarintSize64][1].
    // [1]: https://github.com/protocolbuffers/protobuf/blob/v28.3/src/google/protobuf/io/coded_stream.h#L1744-L1756
    // Safety: value | 1 is non-zero.
    let log2value = unsafe { NonZeroU64::new_unchecked(value | 1) }.ilog2();
    ((log2value * 9 + (64 + 9)) / 64) as usize
}

/// Decodes a LEB128-encoded variable length integer from the buffer.
#[inline]
pub fn decode_varint(buf: &mut impl Buf) -> Result<u64, DecodeError> {
    let bytes = buf.chunk();
    let len = bytes.len();
    if len == 0 {
        return Err(DecodeErrorKind::InvalidVarint.into());
    }

    let byte = bytes[0];
    if byte < 0x80 {
        buf.advance(1);
        Ok(u64::from(byte))
    } else if len > 10 || bytes[len - 1] < 0x80 {
        let (value, advance) = decode_varint_slice(bytes)?;
        buf.advance(advance);
        Ok(value)
    } else {
        decode_varint_slow(buf)
    }
}

/// Decodes a LEB128-encoded variable length integer from the slice, returning the value and the
/// number of bytes read.
///
/// Based loosely on [`ReadVarint64FromArray`][1] with a varint overflow check from
/// [`ConsumeVarint`][2].
///
/// ## Safety
///
/// The caller must ensure that `bytes` is non-empty and either `bytes.len() >= 10` or the last
/// element in bytes is < `0x80`.
///
/// [1]: https://github.com/google/protobuf/blob/3.3.x/src/google/protobuf/io/coded_stream.cc#L365-L406
/// [2]: https://github.com/protocolbuffers/protobuf-go/blob/v1.27.1/encoding/protowire/wire.go#L358
#[inline]
fn decode_varint_slice(bytes: &[u8]) -> Result<(u64, usize), DecodeError> {
    // Fully unrolled varint decoding loop. Splitting into 32-bit pieces gives better performance.

    // Use assertions to ensure memory safety, but it should always be optimized after inline.
    assert!(!bytes.is_empty());
    assert!(bytes.len() > 10 || bytes[bytes.len() - 1] < 0x80);

    let mut b: u8 = unsafe { *bytes.get_unchecked(0) };
    let mut part0: u32 = u32::from(b);
    if b < 0x80 {
        return Ok((u64::from(part0), 1));
    };
    part0 -= 0x80;
    b = unsafe { *bytes.get_unchecked(1) };
    part0 += u32::from(b) << 7;
    if b < 0x80 {
        return Ok((u64::from(part0), 2));
    };
    part0 -= 0x80 << 7;
    b = unsafe { *bytes.get_unchecked(2) };
    part0 += u32::from(b) << 14;
    if b < 0x80 {
        return Ok((u64::from(part0), 3));
    };
    part0 -= 0x80 << 14;
    b = unsafe { *bytes.get_unchecked(3) };
    part0 += u32::from(b) << 21;
    if b < 0x80 {
        return Ok((u64::from(part0), 4));
    };
    part0 -= 0x80 << 21;
    let value = u64::from(part0);

    b = unsafe { *bytes.get_unchecked(4) };
    let mut part1: u32 = u32::from(b);
    if b < 0x80 {
        return Ok((value + (u64::from(part1) << 28), 5));
    };
    part1 -= 0x80;
    b = unsafe { *bytes.get_unchecked(5) };
    part1 += u32::from(b) << 7;
    if b < 0x80 {
        return Ok((value + (u64::from(part1) << 28), 6));
    };
    part1 -= 0x80 << 7;
    b = unsafe { *bytes.get_unchecked(6) };
    part1 += u32::from(b) << 14;
    if b < 0x80 {
        return Ok((value + (u64::from(part1) << 28), 7));
    };
    part1 -= 0x80 << 14;
    b = unsafe { *bytes.get_unchecked(7) };
    part1 += u32::from(b) << 21;
    if b < 0x80 {
        return Ok((value + (u64::from(part1) << 28), 8));
    };
    part1 -= 0x80 << 21;
    let value = value + ((u64::from(part1)) << 28);

    b = unsafe { *bytes.get_unchecked(8) };
    let mut part2: u32 = u32::from(b);
    if b < 0x80 {
        return Ok((value + (u64::from(part2) << 56), 9));
    };
    part2 -= 0x80;
    b = unsafe { *bytes.get_unchecked(9) };
    part2 += u32::from(b) << 7;
    // Check for u64::MAX overflow. See [`ConsumeVarint`][1] for details.
    // [1]: https://github.com/protocolbuffers/protobuf-go/blob/v1.27.1/encoding/protowire/wire.go#L358
    if b < 0x02 {
        return Ok((value + (u64::from(part2) << 56), 10));
    };

    // We have overrun the maximum size of a varint (10 bytes) or the final byte caused an overflow.
    // Assume the data is corrupt.
    Err(DecodeErrorKind::InvalidVarint.into())
}

/// Decodes a LEB128-encoded variable length integer from the buffer, advancing the buffer as
/// necessary.
///
/// Contains a varint overflow check from [`ConsumeVarint`][1].
///
/// [1]: https://github.com/protocolbuffers/protobuf-go/blob/v1.27.1/encoding/protowire/wire.go#L358
#[inline(never)]
#[cold]
fn decode_varint_slow(buf: &mut impl Buf) -> Result<u64, DecodeError> {
    let mut value = 0;
    for count in 0..min(10, buf.remaining()) {
        let byte = buf.get_u8();
        value |= u64::from(byte & 0x7F) << (count * 7);
        if byte <= 0x7F {
            // Check for u64::MAX overflow. See [`ConsumeVarint`][1] for details.
            // [1]: https://github.com/protocolbuffers/protobuf-go/blob/v1.27.1/encoding/protowire/wire.go#L358
            if count == 9 && byte >= 0x02 {
                return Err(DecodeErrorKind::InvalidVarint.into());
            } else {
                return Ok(value);
            }
        }
    }

    Err(DecodeErrorKind::InvalidVarint.into())
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn varint() {
        fn check(value: u64, encoded: &[u8]) {
            // Small buffer.
            let mut buf = Vec::with_capacity(1);
            encode_varint(value, &mut buf);
            assert_eq!(buf, encoded);

            // Large buffer.
            let mut buf = Vec::with_capacity(100);
            encode_varint(value, &mut buf);
            assert_eq!(buf, encoded);

            assert_eq!(encoded_len_varint(value), encoded.len());

            // See: https://github.com/tokio-rs/prost/pull/1008 for copying reasoning.
            let mut encoded_copy = encoded;
            let roundtrip_value = decode_varint(&mut encoded_copy).expect("decoding failed");
            assert_eq!(value, roundtrip_value);

            let (roundtrip_value, advance) = decode_varint_slice(encoded).expect("decoding failed");
            assert_eq!(value, roundtrip_value);
            assert_eq!(encoded.len(), advance);

            let mut encoded_copy = encoded;
            let roundtrip_value =
                decode_varint_slow(&mut encoded_copy).expect("slow decoding failed");
            assert_eq!(value, roundtrip_value);
        }

        check(2u64.pow(0) - 1, &[0x00]);
        check(2u64.pow(0), &[0x01]);

        check(2u64.pow(7) - 1, &[0x7F]);
        check(2u64.pow(7), &[0x80, 0x01]);
        check(300, &[0xAC, 0x02]);

        check(2u64.pow(14) - 1, &[0xFF, 0x7F]);
        check(2u64.pow(14), &[0x80, 0x80, 0x01]);

        check(2u64.pow(21) - 1, &[0xFF, 0xFF, 0x7F]);
        check(2u64.pow(21), &[0x80, 0x80, 0x80, 0x01]);

        check(2u64.pow(28) - 1, &[0xFF, 0xFF, 0xFF, 0x7F]);
        check(2u64.pow(28), &[0x80, 0x80, 0x80, 0x80, 0x01]);

        check(2u64.pow(35) - 1, &[0xFF, 0xFF, 0xFF, 0xFF, 0x7F]);
        check(2u64.pow(35), &[0x80, 0x80, 0x80, 0x80, 0x80, 0x01]);

        check(2u64.pow(42) - 1, &[0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F]);
        check(2u64.pow(42), &[0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x01]);

        check(
            2u64.pow(49) - 1,
            &[0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F],
        );
        check(
            2u64.pow(49),
            &[0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x01],
        );

        check(
            2u64.pow(56) - 1,
            &[0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F],
        );
        check(
            2u64.pow(56),
            &[0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x01],
        );

        check(
            2u64.pow(63) - 1,
            &[0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F],
        );
        check(
            2u64.pow(63),
            &[0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x01],
        );

        check(
            u64::MAX,
            &[0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x01],
        );
    }

    const U64_MAX_PLUS_ONE: &[u8] = &[0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x02];

    #[test]
    fn varint_overflow() {
        let mut copy = U64_MAX_PLUS_ONE;
        decode_varint(&mut copy).expect_err("decoding u64::MAX + 1 succeeded");
    }

    #[test]
    fn variant_slow_overflow() {
        let mut copy = U64_MAX_PLUS_ONE;
        decode_varint_slow(&mut copy).expect_err("slow decoding u64::MAX + 1 succeeded");
    }

    #[test]
    fn encode_varint_chunk_boundaries_and_segmented() {
        use ::bytes::buf::UninitSlice;

        /// A `BufMut` that exposes at most `max_chunk` bytes per `chunk_mut()` call,
        /// exercising the `< 10` byte slow path and partial-chunk boundaries.
        struct CappedChunkBuf {
            inner: Vec<u8>,
            max_chunk: usize,
        }

        unsafe impl BufMut for CappedChunkBuf {
            fn remaining_mut(&self) -> usize {
                usize::MAX - self.inner.len()
            }

            unsafe fn advance_mut(&mut self, cnt: usize) {
                let len = self.inner.len();
                // SAFETY: caller guarantees `cnt` bytes of spare capacity were initialized.
                unsafe { self.inner.set_len(len + cnt) };
            }

            fn chunk_mut(&mut self) -> &mut UninitSlice {
                if self.inner.len() == self.inner.capacity() {
                    self.inner.reserve(self.max_chunk.max(1));
                }
                let spare = self.inner.spare_capacity_mut();
                let n = spare.len().min(self.max_chunk);
                UninitSlice::uninit(&mut spare[..n])
            }
        }

        fn reference_leb128(mut value: u64) -> Vec<u8> {
            let mut out = Vec::with_capacity(10);
            loop {
                if value < 0x80 {
                    out.push(value as u8);
                    break;
                }
                out.push(((value & 0x7F) | 0x80) as u8);
                value >>= 7;
            }
            out
        }

        let mut test_values = Vec::new();
        test_values.extend(0u64..=256);
        for shift in 0..64 {
            let p = 1u64 << shift;
            test_values.push(p.wrapping_sub(1));
            test_values.push(p);
            test_values.push(p.wrapping_add(1));
        }
        test_values.push(u64::MAX - 1);
        test_values.push(u64::MAX);

        // Deterministic SplitMix64 coverage across all 64 bit widths.
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        for i in 0..2048u32 {
            state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^= z >> 31;
            let bits = (i % 64) + 1;
            let mask = if bits == 64 {
                u64::MAX
            } else {
                (1u64 << bits) - 1
            };
            test_values.push(z & mask);
        }

        for value in test_values {
            let expected = reference_leb128(value);
            let len = expected.len();

            // 1. Preallocated Vec (chunk.len() >= 10 fast path).
            let mut vec_buf = Vec::with_capacity(16);
            encode_varint(value, &mut vec_buf);
            assert_eq!(
                vec_buf, expected,
                "preallocated Vec mismatch for {value:#x}"
            );

            // 2. BytesMut (preallocated and empty).
            let mut bm = ::bytes::BytesMut::with_capacity(16);
            encode_varint(value, &mut bm);
            assert_eq!(&bm[..], &expected[..], "BytesMut mismatch for {value:#x}");

            // 3. Exact-sized fixed slice (chunk.len() == len, tests slow path for len < 10
            //    and exact 10-byte fast path for len == 10).
            let mut exact = vec![0xAAu8; len];
            {
                let mut slice = exact.as_mut_slice();
                encode_varint(value, &mut slice);
                assert!(slice.is_empty());
            }
            assert_eq!(exact, expected, "exact slice mismatch for {value:#x}");

            // 4. Fixed slice with 9 vs 10 bytes remaining (chunk.len() == 9 slow vs 10 fast).
            for cap in [9usize, 10, 11] {
                if cap >= len {
                    let mut backing = vec![0x5Au8; cap];
                    let rem_after = {
                        let mut slice = backing.as_mut_slice();
                        encode_varint(value, &mut slice);
                        slice.len()
                    };
                    assert_eq!(rem_after, cap - len);
                    assert_eq!(
                        &backing[..len],
                        &expected[..],
                        "slice cap={cap} mismatch for {value:#x}"
                    );
                }
            }

            // 5. Segmented BufMut with small chunks (1, 3, 9, 10 bytes).
            for max_chunk in [1usize, 3, 9, 10] {
                let mut capped = CappedChunkBuf {
                    inner: Vec::with_capacity(max_chunk),
                    max_chunk,
                };
                encode_varint(value, &mut capped);
                assert_eq!(
                    capped.inner, expected,
                    "capped chunk={max_chunk} mismatch for {value:#x}"
                );
            }
        }
    }
}
