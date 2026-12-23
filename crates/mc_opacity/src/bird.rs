// Vulkan opacity micromap 的 bird 曲线。每层的位置和顶点顺序都参与下一层细分。
// https://docs.vulkan.org/spec/latest/chapters/raytraversal.html#ray-opacity-micromap
pub(crate) type Triangle = [[u32; 2]; 3];

pub(crate) fn visit(level: u16, tri: Triangle, emit: &mut impl FnMut(Triangle)) {
    // 调用方的二态上限为 12 级，每层最多留下三个兄弟。
    assert!(level <= 12);
    let mut pending = [(level, tri); 37];
    let mut len = 1;
    while len > 0 {
        len -= 1;
        let (level, tri) = pending[len];
        if level == 0 {
            emit(tri);
            continue;
        }
        let [a, b, c] = tri;
        let mid = |a: [u32; 2], b: [u32; 2]| [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2];
        let (ab, bc, ac) = (mid(a, b), mid(b, c), mid(a, c));
        for child in [[a, ab, ac], [ac, bc, ab], [ab, b, bc], [bc, ac, c]]
            .into_iter()
            .rev()
        {
            pending[len] = (level - 1, child);
            len += 1;
        }
    }
}
