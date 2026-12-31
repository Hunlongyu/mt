# Lucide

功能图标来自 [lucide-static 0.460.0](https://www.npmjs.com/package/lucide-static/v/0.460.0)，保留[原始许可](LICENSE.txt)。图标采用 24×24 画布和 `currentColor` 描边。

原生程序由 [src/ui.rs](../../../src/ui.rs) 按需嵌入本目录 SVG。HTML 使用 [icons.js](../../../prototypes/icons.js) 中对应 SVG 的内部图形，避免本地文件协议下跨文件加载符号。更新时一并核对两处路径、图标名与许可。
