//! Geometry shared by the running UI and the Windows resource compiler.
pub fn parts(x: f32, y: f32, size: f32, face: u32, eyes: u32) -> [([f32; 4], f32, u32); 3] {
    let eye = |offset: f32| {
        (
            [x + size * offset, y + size * 0.36, size * 0.12, size * 0.28],
            size * 0.06,
            eyes,
        )
    };
    [([x, y, size, size], size * 0.5, face), eye(0.32), eye(0.56)]
}
