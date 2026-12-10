//! A node's layout cache: Taffy's, plus the results Taffy has to forget (added by JuniperMusic).
//!
//! Taffy keeps one final layout per node and one size per kind of constraint, so the passes a
//! grid or a flex container makes over an item (min-content, max-content, then each width it
//! tries) evict each other. A block container measured in such a pass lays out every child
//! for real, so every pass lays the item's whole subtree out again, and a change anywhere in a
//! page (a hovered card, the next lyric line) laid the page out many times over. This keeps
//! the last few results per exact input as well, until the node changes.
//!
//! When a kept result may stand in for laying out again (`BaseDocument::compute_child_layout`):
//! a node's children hold the layout of its last real layout, which Taffy reuses as final,
//! unless the node was measured since (`measured`). A size never needs more than the result.
//! A layout inside a measure is redone for real before the frame is painted (the measured
//! ancestor is laid out again, which lays out everything under it whose layout is not final),
//! so it needs only the result too. A layout that used kept results is not final itself.

use taffy::{AvailableSpace, Cache, LayoutInput, LayoutOutput, RunMode, Size};

/// Results kept beyond Taffy's own: enough for the passes the stage's grid makes over a lyric
/// row (13 to 20 inputs). One is about 110 bytes; most nodes see a few inputs.
const KEPT: usize = 24;

#[derive(Debug, Clone, Default)]
pub struct LayoutCache {
    taffy: Cache,
    /// Results by exact input, oldest replaced first once full.
    kept: Vec<(LayoutInput, LayoutOutput)>,
    /// Where the next result goes once `kept` is full.
    next: usize,
    /// The node's children no longer hold its last layout: it was measured since (measuring a
    /// container may lay its children out for that size), or its last layout used kept
    /// results. It is laid out again before Taffy's final layout is reused.
    measured: bool,
}

impl LayoutCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Taffy's lookup, but no final layout while the children do not hold it.
    pub fn get(
        &self,
        known_dimensions: Size<Option<f32>>,
        available_space: Size<AvailableSpace>,
        run_mode: RunMode,
    ) -> Option<LayoutOutput> {
        if run_mode == RunMode::PerformLayout && self.measured {
            return None;
        }
        self.taffy.get(known_dimensions, available_space, run_mode)
    }

    /// The result the node gave for exactly `inputs` since it last changed.
    pub fn recall(&self, inputs: &LayoutInput) -> Option<LayoutOutput> {
        self.kept
            .iter()
            .find(|(kept, _)| kept == inputs)
            .map(|(_, output)| *output)
    }

    /// Taffy's store.
    pub fn store(
        &mut self,
        known_dimensions: Size<Option<f32>>,
        available_space: Size<AvailableSpace>,
        run_mode: RunMode,
        layout_output: LayoutOutput,
    ) {
        match run_mode {
            RunMode::PerformLayout => self.measured = false,
            RunMode::ComputeSize => self.measured = true,
            RunMode::PerformHiddenLayout => {}
        }
        self.taffy.store(known_dimensions, available_space, run_mode, layout_output);
    }

    /// Stores what laying the node out for `inputs` gave. A layout that `used_kept` results
    /// is only kept: its children do not all hold it.
    pub fn store_result(&mut self, inputs: LayoutInput, output: LayoutOutput, used_kept: bool) {
        if inputs.run_mode == RunMode::PerformHiddenLayout {
            return;
        }
        if used_kept && inputs.run_mode == RunMode::PerformLayout {
            self.measured = true;
        } else {
            self.store(inputs.known_dimensions, inputs.available_space, inputs.run_mode, output);
        }
        if let Some(kept) = self.kept.iter_mut().find(|(kept, _)| *kept == inputs) {
            kept.1 = output;
        } else if self.kept.len() < KEPT {
            // Most nodes see a few inputs: grow in steps, never past what is kept.
            let len = self.kept.len();
            if len == self.kept.capacity() {
                self.kept.reserve_exact(len.max(4).min(KEPT - len));
            }
            self.kept.push((inputs, output));
        } else {
            self.kept[self.next] = (inputs, output);
            self.next = (self.next + 1) % KEPT;
        }
    }

    /// Forgets everything: the node, or something it is laid out from, changed.
    pub fn clear(&mut self) {
        self.taffy.clear();
        self.kept.clear();
        self.next = 0;
        self.measured = false;
    }
}
