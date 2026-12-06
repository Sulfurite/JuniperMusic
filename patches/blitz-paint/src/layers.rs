use anyrender::PaintScene;
use kurbo::{Affine, Shape};
use peniko::Mix;
use std::cell::Cell;

const LAYER_LIMIT: usize = 1024;

// Accounting of one paint of one scene. A paint runs on one thread, so the counters are per
// thread: as process-wide statics, a paint on another thread (another window, or headless
// windows in parallel tests) reset the depth mid-paint, and the next pop wrapped it to
// `usize::MAX`, so the push after it overflowed.
thread_local! {
    static LAYERS_USED: Cell<usize> = const { Cell::new(0) };
    static LAYER_DEPTH: Cell<usize> = const { Cell::new(0) };
    static LAYER_DEPTH_USED: Cell<usize> = const { Cell::new(0) };
    static LAYERS_WANTED: Cell<usize> = const { Cell::new(0) };
}

pub(crate) fn reset_layer_stats() {
    for counter in [&LAYERS_USED, &LAYERS_WANTED, &LAYER_DEPTH, &LAYER_DEPTH_USED] {
        counter.set(0);
    }
}

pub(crate) fn maybe_with_layer<S: PaintScene, F: FnOnce(&mut S)>(
    scene: &mut S,
    condition: bool,
    opacity: f32,
    transform: Affine,
    shape: &impl Shape,
    paint_layer: F,
) {
    let layer_used = maybe_push_layer(scene, condition, opacity, transform, shape);
    paint_layer(scene);
    maybe_pop_layer(scene, layer_used);
}

pub(crate) fn maybe_push_layer(
    scene: &mut impl PaintScene,
    condition: bool,
    opacity: f32,
    transform: Affine,
    shape: &impl Shape,
) -> bool {
    if !condition {
        return false;
    }
    LAYERS_WANTED.set(LAYERS_WANTED.get() + 1);

    // Check if clips are above limit
    let layers_available = LAYERS_USED.get() <= LAYER_LIMIT;
    if !layers_available {
        return false;
    }
    let blend_mode = if opacity == 1.0 {
        #[allow(deprecated)]
        Mix::Clip
    } else {
        Mix::Normal
    };

    // Actually push the clip layer
    scene.push_layer(blend_mode, opacity, transform, shape);

    // Update accounting
    LAYERS_USED.set(LAYERS_USED.get() + 1);
    let depth = LAYER_DEPTH.get() + 1;
    LAYER_DEPTH.set(depth);
    LAYER_DEPTH_USED.set(LAYER_DEPTH_USED.get().max(depth));

    true
}

pub(crate) fn maybe_pop_layer(scene: &mut impl PaintScene, condition: bool) {
    if condition {
        scene.pop_layer();
        LAYER_DEPTH.set(LAYER_DEPTH.get().saturating_sub(1));
    }
}
