// 与烘焙纹理顺序相同。地平线附近加密，保留日落时快速变化的颜色。
pub const HEIGHTS: [f32; 3] = [0.25, 0.5, 1.];
pub const ELEVATIONS: [f32; 18] = [
    -20., -12., -8., -6., -4., -2., -1., 0., 1., 2., 4., 8., 15., 25., 40., 55., 70., 90.,
];
pub const WIDTH: usize = 64;
pub const ROWS: usize = 32;
