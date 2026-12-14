# aurea-render

Aurea's rendering: display list, CPU rasterizer, optional GPU backends, text.

Apps use it through [`aurea::render`](https://docs.rs/aurea/latest/aurea/render/). Alone, `CpuRasterizer` draws to pixels with no window.

| Feature | What it adds |
| --- | --- |
| `zengpu` | GPU backend through ZenGPU, on Metal on macOS and Vulkan elsewhere. |
| `wgpu` | wgpu backend, for fitting into a wgpu app. |

## License

Apache-2.0
