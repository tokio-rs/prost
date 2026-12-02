// Packed fields have their own benchmark binary: next to the cases in `varint.rs` they changed
// how `encode_varint` is inlined into that file's loops, and with it those timings.

use bytes::{Buf, BytesMut};
use criterion::{BatchSize, Criterion, Throughput};
use prost::encoding::{uint32, DecodeContext, WireType};

/// Benchmarks encoding and decoding a packed `repeated uint32` field holding `values`.
fn benchmark_packed(criterion: &mut Criterion, name: &str, values: Vec<u32>) {
    fn decode(mut field: impl Buf) -> Vec<u32> {
        let mut values = Vec::new();
        uint32::merge_repeated(
            WireType::LengthDelimited,
            &mut values,
            &mut field,
            DecodeContext::default(),
        )
        .expect("the field decodes");
        values
    }

    let mut encoded = Vec::new();
    uint32::encode_packed(1, &values, &mut encoded);
    // The field without its one-byte key, as `merge_repeated` reads it.
    let field = &encoded[1..];
    // Decoding that stopped early would show up as a speed-up.
    assert_eq!(decode(field), values);
    assert_eq!(decode(BytesMut::from(field).take(field.len())), values);

    let mut group = criterion.benchmark_group(format!("packed/{name}"));
    group.throughput(Throughput::Elements(values.len() as u64));

    group.bench_function("encode", |b| {
        let mut buf = BytesMut::with_capacity(encoded.len());
        b.iter(|| {
            buf.clear();
            uint32::encode_packed(1, &values, &mut buf);
            std::hint::black_box(&buf);
        })
    });

    group.bench_function("decode/slice", |b| {
        b.iter(|| {
            std::hint::black_box(decode(field));
        })
    });

    // A length-limited view of a `BytesMut`, as a gRPC server hands a message to `decode`.
    group.bench_function("decode/BytesMut", |b| {
        b.iter_batched_ref(
            || BytesMut::from(field),
            |buf| {
                std::hint::black_box(decode(buf.take(field.len())));
            },
            BatchSize::LargeInput,
        )
    });

    group.finish();
}

fn main() {
    let mut criterion = Criterion::default().configure_from_args();

    // Benchmark a packed field of 50,000 token ids over a vocabulary of 150,000 (mostly 3 byte
    // varints), as a tokenizer produces them for a large language model prompt.
    benchmark_packed(
        &mut criterion,
        "token_ids",
        (0..50_000u32)
            .map(|index| index.wrapping_mul(0x9E37_79B9) % 150_000)
            .collect(),
    );

    // Benchmark a packed field of 50,000 values of mixed width (1 to 5 bytes).
    benchmark_packed(
        &mut criterion,
        "mixed",
        (0..50_000u32)
            .map(|index| {
                let value = index.wrapping_mul(0x9E37_79B9);
                value >> (value % 32)
            })
            .collect(),
    );

    // Benchmark a packed field of a few values.
    benchmark_packed(
        &mut criterion,
        "small",
        vec![1, 150, 3_000, 70_000, 5, 20_000, 300, 9],
    );

    criterion.final_summary();
}
