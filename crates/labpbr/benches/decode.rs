use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use labpbr::{Decoder, Image};
use std::hint::black_box;
fn bench(c: &mut Criterion) {
    let decoder = Decoder::default();
    let mut group = c.benchmark_group("labpbr/sprite");
    for (name, n) in [
        ("dielectric", 0),
        ("normal_specular", 1),
        ("standard_metals", 2),
        ("animated_4_frames", 3),
    ] {
        let frames = if n == 3 { 4 } else { 1 };
        let side = 128u32;
        let bytes = |kind: u32| -> Vec<u8> {
            (0..side * side * frames)
                .flat_map(|i| {
                    let r = i.wrapping_mul(2654435761).rotate_left(9);
                    match kind {
                        1 => [r as u8, (r >> 8) as u8, 255, 127],
                        _ => [
                            r as u8,
                            if n == 2 {
                                230 + (r % 8) as u8
                            } else {
                                (r % 220) as u8
                            },
                            (r >> 8) as u8,
                            (r >> 16) as u8,
                        ],
                    }
                })
                .collect()
        };
        let colors: Vec<Vec<u8>> = (0..8)
            .map(|m| vec![160; ((side >> m).pow(2) * frames * 4) as usize])
            .collect();
        let colors: Vec<_> = colors
            .iter()
            .enumerate()
            .map(|(m, b)| Image::new(side >> m, (side >> m) * frames, b).unwrap())
            .collect();
        let normals = bytes(1);
        let spec = bytes(2);
        let image = |b| Image::new(side, side * frames, b).unwrap();
        group.throughput(Throughput::Elements(u64::from(side * side * frames)));
        group.bench_function(name, |b| {
            b.iter(|| {
                black_box(
                    decoder
                        .decode(
                            [side; 2],
                            black_box(&colors),
                            (n != 0).then(|| image(&normals)),
                            Some(image(&spec)),
                        )
                        .unwrap(),
                )
            })
        });
    }
    group.finish();
}
criterion_group!(benches, bench);
criterion_main!(benches);
