# 第三方组件

MT 自有代码使用 [MIT](LICENSE)。原生依赖的精确版本、来源和校验和见 [Cargo.lock](Cargo.lock)，可通过 `cargo metadata --locked --format-version 1` 查看各包声明。

[Windows x64 依赖许可清单](resources/licenses/cargo-runtime.txt)列出该目标的直接和间接运行依赖、选用的许可及版权声明。发布压缩包在 `resources/licenses` 下保留这些文件。

## 原生程序

| 组件 | 版本与来源 | 许可 |
| --- | --- | --- |
| NSH 窗口、视图与基础控件 | [nsh-platform-windows、nsh-core、nsh-base 0.12.0](https://github.com/longbridge/nsh) | [Apache-2.0](resources/licenses/Apache-2.0.txt) |
| 更新清单、摘要校验与差分补丁 | [nsh-updater 0.12.0](https://github.com/longbridge/nsh)、[semver 1.0.28](https://github.com/dtolnay/semver) | [Apache-2.0](resources/licenses/Apache-2.0.txt) |
| 补丁压缩 | [Zstandard 1.6.0](https://github.com/facebook/zstd) | [BSD-3-Clause](resources/licenses/zstd.txt) |
| 图像内嵌编码 | [base64 0.23.1](https://github.com/marshallpierce/rust-base64) | [Apache-2.0](resources/licenses/Apache-2.0.txt) 或 MIT |
| 剪贴板图像、启动图标解码与 PNG 编码 | [image 0.25.10](https://github.com/image-rs/image) | [Apache-2.0](resources/licenses/Apache-2.0.txt) 或 MIT |
| 启动项和分类的拼音检索 | [pinyin 0.11.0](https://github.com/mozillazg/rust-pinyin) | [MIT](resources/licenses/pinyin.txt) |
| 剪贴板本地时间 | [chrono 0.4.46](https://github.com/chronotope/chrono) | [Apache-2.0](resources/licenses/Apache-2.0.txt) 或 MIT |
| 剪贴板记录去重 | [blake3 1.8.9](https://github.com/BLAKE3-team/BLAKE3) | CC0-1.0、[Apache-2.0](resources/licenses/Apache-2.0.txt) 或 Apache-2.0 WITH LLVM-exception |
| 剪贴板历史存储 | [rusqlite 0.37.0、libsqlite3-sys 0.35.0](https://github.com/rusqlite/rusqlite) | [MIT](resources/licenses/rusqlite.txt) |
| 剪贴板内容加密与密钥清理 | [aes-gcm 0.10.3](https://crates.io/crates/aes-gcm/0.10.3)、[zeroize 1.9.2](https://crates.io/crates/zeroize/1.9.2) | [Apache-2.0](resources/licenses/Apache-2.0.txt) 或 MIT |
| 内置数据库引擎 | [SQLite 3.50.2](https://www.sqlite.org/)，由 libsqlite3-sys 随附 | [公有领域](https://www.sqlite.org/copyright.html) |
| 配置写入和加密备份的临时文件 | [tempfile 3.27.0](https://github.com/Stebalien/tempfile) | [Apache-2.0](resources/licenses/Apache-2.0.txt) 或 MIT |
| 配置序列化 | [serde 1.0.230](https://github.com/serde-rs/serde)、[serde_json 1.0.157](https://github.com/serde-rs/json) | [Apache-2.0](resources/licenses/Apache-2.0.txt) 或 MIT |
| 剪贴板链接解析 | [url 2.5.9](https://github.com/servo/rust-url) | [Apache-2.0](resources/licenses/Apache-2.0.txt) 或 MIT |
| 光标查询、剪贴板工作线程通信与超时 | [tokio 1.55.1](https://github.com/tokio-rs/tokio) | [MIT](resources/licenses/tokio.txt) |
| Windows 剪贴板、辅助功能、窗口、输入与绘图 | [windows、windows-core 0.62.2、windows-numerics 0.3.1、windows-sys 0.61.2](https://github.com/microsoft/windows-rs) | [Apache-2.0](resources/licenses/Apache-2.0.txt) 或 MIT |
| Windows 资源编译 | [winresource 0.1.34](https://github.com/BenjaminRi/winresource) | [MIT](resources/licenses/winresource.txt) |
| 功能图标，原型共用 | [lucide-static 0.460.0](https://www.npmjs.com/package/lucide-static/v/0.460.0) | [ISC 及上游版权声明](resources/icons/lucide/LICENSE.txt) |

## 独立 HTML 原型、测试及文件类型图标

- [应用图标](prototypes/assets/apps/)摘自 [Gil Barbara 的 SVG Logos](https://github.com/gilbarbara/logos)，通过 `@iconify-json/logos@1.2.21` 提取。图标集声明为 CC0-1.0，品牌标识归各自权利人，仅用于识别样例启动项。
- [桌面背景](prototypes/assets/mist.jpg)来自 Alessio Soggetti 的[意大利阿尔卑斯山](https://unsplash.com/photos/mountains-covered-with-fogs-gdE-5Oui1Y0)。[图片记录](prototypes/assets/sunrise.jpg)来自 Justin Luebke 的[多洛米蒂山日出](https://unsplash.com/photos/sunrise-behind-the-mountain-nMdaUdsswl4)。两张照片均按 [Unsplash License](https://unsplash.com/license) 使用。
- [旅行手记长图](prototypes/assets/itinerary.jpg)是使用上述两张样片排版的虚构行程示例。

## 资源 SHA-256

| 来源文件 | SHA-256 |
| --- | --- |
| lucide-static-0.460.0.tgz | `24ec818481591e6795c48cd5d8466d1632c02050aa317801c207f91de9747ae4` |
| logos-1.2.21.tgz | `d4ba118bf759f999e7c83daeddeef6feb8d25d9fcbe915151ad9491e637a0300` |
| mist.jpg | `d81eaf15beca6dcf255a98313a30cf883f1286cc98b90246994989f716e6f805` |
| sunrise.jpg | `1707ee555deb06b86954af0c3e9ae4529bd469d58c4169c06d58d378b24a7f24` |
| itinerary.jpg | `61af1be68c0a3d57eb275e73c4bcb223a2f5e333ca882d91970a247c01d842db` |
