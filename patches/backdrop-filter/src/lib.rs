//! The CSS `backdrop-filter` request that `blitz-paint` passes to `anyrender_vello` as an
//! `anyrender::Paint::Custom`. The fill shape is the element's border box.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BackdropFilter {
    /// Gaussian standard deviation in physical pixels.
    pub blur: f32,
    pub saturate: f32,
    pub brightness: f32,
    pub contrast: f32,
    /// Corner radii in physical pixels: top left, top right, bottom right, bottom left.
    pub radii: [f32; 4],
}

impl Default for BackdropFilter {
    fn default() -> Self {
        Self { blur: 0.0, saturate: 1.0, brightness: 1.0, contrast: 1.0, radii: [0.0; 4] }
    }
}
