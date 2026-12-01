use std::mem;

use bytes::{Buf, BytesMut};
use criterion::{BatchSize, Criterion, Throughput};
use prost::encoding::varint::{decode_varint, encode_varint, encoded_len_varint};
use prost::Message;
use rand::{rngs::StdRng, seq::SliceRandom, SeedableRng};

fn benchmark_varint(criterion: &mut Criterion, name: &str, mut values: Vec<u64>) {
    // Shuffle the values in a stable order.
    values.shuffle(&mut StdRng::seed_from_u64(0));
    let name = format!("varint/{name}");

    let encoded_len = values
        .iter()
        .cloned()
        .map(encoded_len_varint)
        .sum::<usize>() as u64;
    let decoded_len = (values.len() * mem::size_of::<u64>()) as u64;

    criterion
        .benchmark_group(&name)
        .bench_function("encode", {
            let encode_values = values.clone();
            move |b| {
                let mut buf = Vec::<u8>::with_capacity(encode_values.len() * 10);
                b.iter(|| {
                    buf.clear();
                    for &value in &encode_values {
                        encode_varint(value, &mut buf);
                    }
                    std::hint::black_box(&buf);
                })
            }
        })
        .throughput(Throughput::Bytes(encoded_len));

    criterion
        .benchmark_group(&name)
        .bench_function("decode", {
            let decode_values = values.clone();

            move |b| {
                let mut buf = Vec::with_capacity(decode_values.len() * 10);
                for &value in &decode_values {
                    encode_varint(value, &mut buf);
                }

                b.iter(|| {
                    let mut buf = &mut buf.as_slice();
                    while buf.has_remaining() {
                        let result = decode_varint(&mut buf);
                        debug_assert!(result.is_ok());
                        std::hint::black_box(&result);
                    }
                })
            }
        })
        .throughput(Throughput::Bytes(decoded_len));

    criterion
        .benchmark_group(&name)
        .bench_function("encoded_len", move |b| {
            b.iter(|| {
                let mut sum = 0;
                for &value in &values {
                    sum += encoded_len_varint(value);
                }
                std::hint::black_box(sum);
            })
        })
        .throughput(Throughput::Bytes(decoded_len));
}

/// Benchmarks encoding and decoding a message whose only field is a packed field of `$ty`.
macro_rules! benchmark_packed {
    ($criterion:expr, $name:expr, $proto_ty:ident, $ty:ty, $values:expr) => {{
        #[derive(Clone, PartialEq, prost::Message)]
        struct Packed {
            #[prost($proto_ty, repeated, tag = "1")]
            values: Vec<$ty>,
        }

        let message = Packed { values: $values };
        let encoded = message.encode_to_vec();

        let mut group = $criterion.benchmark_group(format!("packed/{}", $name));
        group.throughput(Throughput::Elements(message.values.len() as u64));

        group.bench_function("encode/BytesMut", |b| {
            let mut buf = BytesMut::with_capacity(encoded.len());
            b.iter(|| {
                buf.clear();
                message.encode(&mut buf).unwrap();
                std::hint::black_box(&buf);
            })
        });

        group.bench_function("encode/Vec", |b| {
            let mut buf = Vec::<u8>::with_capacity(encoded.len());
            b.iter(|| {
                buf.clear();
                message.encode(&mut buf).unwrap();
                std::hint::black_box(&buf);
            })
        });

        group.bench_function("decode/slice", |b| {
            b.iter(|| {
                let decoded = Packed::decode(encoded.as_slice());
                debug_assert!(decoded.is_ok());
                std::hint::black_box(&decoded);
            })
        });

        // A length-limited view of a `BytesMut`, as a gRPC server hands a message to `decode`.
        group.bench_function("decode/BytesMut", |b| {
            b.iter_batched_ref(
                || BytesMut::from(encoded.as_slice()),
                |buf| {
                    let decoded = Packed::decode(buf.take(encoded.len()));
                    debug_assert!(decoded.is_ok());
                    std::hint::black_box(&decoded);
                },
                BatchSize::LargeInput,
            )
        });

        group.finish();
    }};
}

/// `count` token ids over a vocabulary of `vocabulary` entries, as a tokenizer produces them for
/// a large language model prompt. With `skewed`, small ids are the most frequent.
fn token_ids(count: usize, vocabulary: u32, skewed: bool) -> Vec<u32> {
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    (0..count)
        .map(|_| {
            // A linear congruential generator: the values only need to be spread out and stable.
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let id = (state >> 33) as u32 % vocabulary;
            if skewed {
                (u64::from(id) * u64::from(id) / u64::from(vocabulary)) as u32
            } else {
                id
            }
        })
        .collect()
}

fn main() {
    let mut criterion = Criterion::default().configure_from_args();

    // Benchmark encoding and decoding 100 small (1 byte) varints.
    benchmark_varint(&mut criterion, "small", (0..100).collect());

    // Benchmark encoding and decoding 100 medium (5 byte) varints.
    benchmark_varint(&mut criterion, "medium", (1 << 28..).take(100).collect());

    // Benchmark encoding and decoding 100 large (10 byte) varints.
    benchmark_varint(&mut criterion, "large", (1 << 63..).take(100).collect());

    // Benchmark encoding and decoding 100 varints of mixed width (average 5.5 bytes).
    benchmark_varint(
        &mut criterion,
        "mixed",
        (0..10)
            .flat_map(move |width| {
                let exponent = width * 7;
                (0..10).map(move |offset| offset + (1 << exponent))
            })
            .collect(),
    );

    // Benchmark a message holding a packed field of 50,000 token ids over a vocabulary of 150,000
    // (mostly 3 byte varints), and the same with small ids the most frequent.
    benchmark_packed!(
        criterion,
        "token_ids",
        uint32,
        u32,
        token_ids(50_000, 150_000, false)
    );
    benchmark_packed!(
        criterion,
        "token_ids_skewed",
        uint32,
        u32,
        token_ids(50_000, 150_000, true)
    );

    // Benchmark a packed field of 50,000 64 bit values of every varint width.
    benchmark_packed!(
        criterion,
        "uint64_mixed",
        uint64,
        u64,
        (0..50_000u64)
            .map(|index| {
                let value = index.wrapping_mul(0x9E37_79B9_7F4A_7C15);
                value >> (value % 64)
            })
            .collect()
    );

    // Benchmark a packed field of a few values.
    benchmark_packed!(
        criterion,
        "small",
        uint32,
        u32,
        vec![1, 150, 3_000, 70_000, 5, 20_000, 300, 9]
    );

    criterion.final_summary();
}
