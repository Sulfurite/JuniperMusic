# AnyRender Vello 0.6.2

This copy is based on crates.io `anyrender_vello` 0.6.2, from [AnyRender revision 86c9551](https://github.com/DioxusLabs/anyrender/tree/86c9551ba24afc9c3bd9901066da418b67c5f04c/crates/anyrender_vello). It is redistributed under Apache-2.0.

Vello keeps a cloned texture alive for each registered image override. When stock AnyRender removes a custom paint source, it calls `suspend()` without exposing `CustomPaintCtx`, so textures last registered by that source remain in Vello until the whole renderer is dropped. Scrolling motion covers out of view, navigating and toggling a canvas could accumulate orphaned image overrides.

Each source tracks its registered textures. Removing a source unregisters its remaining textures, and suspending the renderer clears the tracked handles before dropping the Vello image map. The scene painter scales a custom texture to the requested canvas dimensions, so video and other effects can cap their GPU backing resolution.

`CustomPaintCtx::register_texture` returns `None` when a texture cannot be copied to Vello's image atlas. It requires `Rgba8Unorm`, one sample and `COPY_SRC`. Callers can keep displaying their fallback content if the texture is rejected.

The window renderer handles swapchain acquisition before rendering. It retries once after reconfiguring a lost or outdated surface, skips transient timeouts, and ignores zero-sized resize notifications. Remove these changes when the upstream presenter has equivalent handling.
