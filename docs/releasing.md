# Windows 构建与发布

只有在获得明确发布授权后才推送版本标签。[发布工作流](../.github/workflows/windows.yml) 仅由推送 `v*.*.*` 标签触发，普通分支推送和 PR 不触发，也没有手动入口。

1. 核对 [Cargo.toml](../Cargo.toml) 中 `mt` 的完整版本及锁文件。标签为 `v` 加完整版本，主、次、补丁版本均不允许前导零。例如 `0.2.0-dev.0` 只能使用 `v0.2.0-dev.0`，不能直接发布为 `v0.2.0`。
2. 检查本地和远端没有同名标签或 Release，确认功能范围、桌面验收结果和依赖许可。可在 `docs/releases/<标签>.md` 写中文发布说明，缺省时自动生成。仅推送已授权的单个标签。
3. Windows x64 MSVC 构建任务校验官方仓库、标签和完整版本，依次执行格式检查、Clippy、主程序及更新清单测试、Release 构建和打包。所有标签共用[发布队列](https://docs.github.com/en/actions/how-tos/write-workflows/choose-when-workflows-run/control-workflow-concurrency)，从选择上一版到发布结束依次执行。
4. 构建成功后，发布任务校验下载的产物和远端标签指向。含预发布后缀的标签只创建预发布。正式版发布前再次检查历史正式版本，较老标签不会抢占 Latest。[GitHub CLI](https://cli.github.com/manual/gh_release_create) 先把资产上传到草稿，再公开 Release。中断后先核对是否有同名草稿，禁止直接覆盖。
5. 发布后核对提交、版本、资产摘要和下载结果。正式版另按下文验收更新清单。CI 不代替真实桌面交互和独立机器验收。

Actions 产物 `mt-windows-x64` 保留 14 天，与 Release 共用以下文件。

- `mt.exe` 为单文件程序。
- `mt-<版本>-windows-x64.zip` 包含同一程序、项目许可和第三方许可材料。更新依赖时用 `cargo tree --locked --target x86_64-pc-windows-msvc -e normal --prefix none` 核对[运行依赖许可清单](../resources/licenses/cargo-runtime.txt)，同步包名、版本和适用的许可声明。
- 正式版的 `latest.json` 是 NSH 更新清单，`mt.exe.zst` 是符合条件时才生成的增量补丁。
- `SHA256SUMS.txt` 列出本次发布的程序、压缩包、更新清单和补丁各自的 SHA-256。预发布只有程序、压缩包和校验清单。

## 正式版更新清单

[生成器](../examples/update_manifest.rs) 以 Cargo 版本为准。应用标识为 `dev.hly.com.mt`，平台取自 `nsh_updater::platform()`，Windows x64 对应 `windows-x86_64`。版本和补丁的 `from` 都是无 `v` 前缀的三段版本号。完整程序地址为 `https://github.com/Hunlongyu/mt/releases/download/v<版本>/mt.exe`，清单记录实际文件的字节数和 SHA-256。

构建任务通过 GitHub 的 [Latest Release API](https://docs.github.com/en/rest/releases/releases#get-the-latest-release) 选择上一正式版，排除草稿、预发布和不规范标签。校验仓库、标签页、程序下载地址、上传状态、大小和 GitHub 提供的 `sha256:` 摘要。新旧程序均须非空且不超过 128 MiB。若没有可验证的旧程序、下载失败、摘要不符或基线版本不低于目标版本，则只提供完整程序。

生成器直接用两版 `mt.exe` 的原始字节调用 `nsh_updater::delta::make`。补丁必须比新程序小，且经 `delta::apply` 重建并校验通过，才会写到同目录的 `mt.exe.zst`。补丁条目记录自身大小、SHA-256 和下载地址，`base`、`result` 分别是旧程序与新程序的 SHA-256。补丁生成或重建出错会停止发布。

清单直接来自官方 GitHub HTTPS，或由 GitHub API 提供官方资产大小和摘要后经镜像校验获取。未使用额外签名。镜像仅可传输已有可信大小和摘要的文件。首次接入时，旧版无需已发布过更新清单。

## 验收

- 在 Windows x64 运行 `cargo test --locked --example update_manifest`，用合成字节验证正式版本检查、NSH 清单读取、补丁重建和全量回退，无需下载或运行旧版程序。
- 正式版本可在独立目录准备本次的 `mt.exe`，运行 `cargo run --locked --example update_manifest -- <目录>`。验证补丁时追加上一版的无前缀版本号、旧程序路径、GitHub 返回的 64 位小写十六进制摘要。每次使用新目录，生成器不覆盖已有清单和补丁。
- 正式发布后核对[当前更新清单](https://github.com/Hunlongyu/mt/releases/latest/download/latest.json)与目标 Release 一致，分别验证从上一正式版增量更新和无适用补丁时的完整下载。预发布后检查正式版入口保持不变。替换、取消和回退验收见[更新设计](updating.md)。
