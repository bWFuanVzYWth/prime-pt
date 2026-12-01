use super::*;
fn img(w: u32, h: u32, p: &[u8]) -> Image<'_> {
    Image::new(w, h, p).unwrap()
}

#[test]
fn all_256_codes_preserve_mers_boundaries_ior_and_alpha() {
    let spec: Vec<_> = (0..=255u8).flat_map(|v| [v; 4]).collect();
    let color = [157u8; 1024];
    let base = img(256, 1, &color);
    let m = Decoder::default()
        .decode([256, 1], &[base], None, Some(img(256, 1, &spec)))
        .unwrap();
    for v in 0..=255u8 {
        let x = u32::from(v);
        let mers = m.mers.as_ref().unwrap().texel(0, 0, x, 0).unwrap();
        let metal = (230..=237).contains(&v) || v == 255;
        assert_eq!(
            mers,
            [
                if metal { 255 } else { 0 },
                if v == 255 {
                    0
                } else {
                    ((u32::from(v) * 255 + 127) / 254) as u8
                },
                255 - v,
                ((u32::from(v.saturating_sub(65)) * 255 + 95) / 190) as u8
            ]
        );
        let aux = m.auxiliary.as_ref().unwrap().texel(0, 0, x, 0).unwrap();
        let ior = 1. + 1.5 * f64::from(aux[3]) / 255.;
        let f0 = if v <= 229 {
            (f64::from(v) / 255.).clamp(0.02, 0.17)
        } else {
            0.04
        };
        assert!((ior - (1. + f0.sqrt()) / (1. - f0.sqrt())).abs() <= 0.75 / 255. + 1e-6);
        assert_eq!(&aux[..3], &[128, 128, 0]);
        let c = m.color.as_ref().unwrap().texel(0, 0, x, 0).unwrap();
        assert_eq!(c[3], 157);
        if !(230..=237).contains(&v) {
            assert_eq!(c, [157; 4]);
        }
    }
    assert_eq!(m.emission_maximum, Some(1.));
    assert!(m.subsurface);
}

#[test]
fn standard_metal_tint_is_applied_once_in_linear_space() {
    // 金的红/绿/蓝 eta 与 k 使用旧项目锁定值；颜色 alpha 不参与 F0。
    let m = Decoder::default()
        .decode(
            [1, 1],
            &[img(1, 1, &[180, 120, 60, 19])],
            None,
            Some(img(1, 1, &[97, 231, 0, 255])),
        )
        .unwrap();
    let c = m.color.unwrap().texel(0, 0, 0, 0).unwrap();
    let mut want = [180, 120, 60, 19u8];
    for (i, (eta, k)) in [(0.18299f64, 3.4242f64), (0.42108, 2.3459), (1.3734, 1.7704)]
        .into_iter()
        .enumerate()
    {
        let f = ((eta - 1.).powi(2) + k * k) / ((eta + 1.).powi(2) + k * k);
        let linear = ((f64::from(want[i]) / 255. + 0.055) / 1.055).powf(2.4);
        want[i] = ((1.055 * (linear * f).powf(1. / 2.4) - 0.055) * 255.).round() as u8;
    }
    assert_eq!(c, want);
}

#[test]
fn mips_filter_decoded_normals_and_ignore_ao_height() {
    let decoder = Decoder::default();
    let base = [img(2, 1, &[255; 8]), img(1, 1, &[255; 4])];
    let a = [0, 128, 0, 255, 255, 128, 255, 0];
    let b = [0, 128, 90, 0, 255, 128, 31, 255];
    let make = |p| {
        decoder
            .decode([2, 1], &base, Some(img(2, 1, p)), None)
            .unwrap()
            .auxiliary
            .unwrap()
    };
    let (a, b) = (make(&a), make(&b));
    for i in 0..2 {
        assert_eq!(a.levels()[i].pixels, b.levels()[i].pixels);
    }
    let f = a.texel(1, 0, 0, 0).unwrap();
    assert_eq!(f[0], 128);
    assert_eq!(f[2], 255);
    assert_eq!(f[3], 85);
    assert!(a.texel(2, 0, 0, 0).is_none());
    // 相反法线的平均长度很小；相同单位法线的分布宽度为零。
    assert_eq!(a.texel(0, 0, 0, 0).unwrap()[2], 0);
}

#[test]
fn repeated_planes_collapse_but_last_frame_differences_survive() {
    let decoder = Decoder::default();
    let base = [img(2, 2, &[255; 16])];
    let mut spec = [82u8; 16];
    let m = decoder
        .decode([1, 1], &base, None, Some(img(2, 2, &spec)))
        .unwrap();
    assert_eq!(m.mers.unwrap().layout(), [1, 1]);
    spec[12..].copy_from_slice(&[0, 255, 255, 254]);
    let m = decoder
        .decode([1, 1], &base, None, Some(img(2, 2, &spec)))
        .unwrap();
    let p = m.mers.unwrap();
    assert_eq!(p.layout(), [2, 4]);
    assert_ne!(p.texel(0, 0, 0, 0), p.texel(0, 3, 0, 0));
    assert_eq!(p.texel(0, 5, 0, 0), p.texel(0, 3, 0, 0));
    assert_eq!(m.emission_maximum, Some(1.));
    let aux = m.auxiliary.unwrap();
    let a = aux.texel(0, 0, 0, 0).unwrap();
    let b = aux.texel(0, 3, 0, 0).unwrap();
    assert_ne!(a[3], b[3]);
    assert_eq!(decoder.blend_auxiliary(a, b, 500)[3], a[3]);
    assert_eq!(blend_mers([0; 4], [255; 4], 500), [128; 4]);
}

#[test]
fn missing_zero_and_sentinel_emission_preserve_host_default() {
    let base = [img(1, 1, &[255; 4])];
    let d = Decoder::default();
    let missing = d.decode([1, 1], &base, None, None).unwrap();
    assert!(
        missing.mers.is_none()
            && missing.auxiliary.is_none()
            && missing.color.is_none()
            && missing.emission_maximum.is_none()
    );
    for alpha in [0, 255] {
        let b = [0, 255, 0, alpha];
        let m = d.decode([1, 1], &base, None, Some(img(1, 1, &b))).unwrap();
        assert!(m.emission_maximum.is_none() && m.color.is_none() && m.auxiliary.is_none());
    }
}

#[test]
fn mismatched_mips_and_invalid_buffers_are_rejected() {
    let b = img(2, 2, &[1; 16]);
    let d = Decoder::default();
    assert!(Image::new(2, 2, &[0; 15]).is_err());
    assert!(d.decode([2, 2], &[b, b], None, None).is_err());
    assert!(d.decode([3, 1], &[b], None, None).is_err());
}

#[test]
fn mip_filters_linear_material_values_after_decoding() {
    // 229 与 230 分属介电和金属；先平均源编码会丢掉半个金属覆盖。
    let spec = [0, 229, 65, 255, 255, 230, 255, 254];
    let base = [img(2, 1, &[255; 8]), img(1, 1, &[255; 4])];
    let m = Decoder::default()
        .decode([2, 1], &base, None, Some(img(2, 1, &spec)))
        .unwrap();
    assert_eq!(m.mers.unwrap().texel(1, 0, 0, 0), Some([128; 4]));
}
