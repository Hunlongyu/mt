# MT 单文件更新

## 设置与检查

在「设置 → 关于 MT」中查看当前版本、启用或关闭自动检查、手动检查和下载。默认在启动约 8 秒后及每 24 小时检查一次，锁屏期间跳过本次自动检查。有新版时托盘「关于」和设置侧栏提示新版本。关闭设置不会中断下载，可以返回取消。完成后需点击「重启更新」才会启动替换。

自动检查开关随「应用」或「保存」写入当前数据根的 `updates.json`。无文件时使用默认值。配置损坏时保留原文件、暂停检查，外部改动时拒绝覆盖。HTML 设置为模拟交互。原生程序遇到旧参数 `--preview` 会在读取用户配置前退出。

## 信任来源与差分

1. [客户端](../src/update.rs)只查询 [Hunlongyu/mt 正式版](https://github.com/Hunlongyu/mt/releases/latest) 的三段稳定标签，使用 Cargo 版本进行 SemVer 比较。低于或等于当前版本时无需清单。锁定标签后请求同一版本的 `latest.json`，检查应用标识 `dev.hly.com.mt`、版本、平台、下载地址、体积和 SHA-256。约束与[发布流程](releasing.md)一致。
2. 信任依据为官方 GitHub HTTPS。直连失败时可通过 `api.github.com` 验证非草稿正式版、清单下载地址、大小和官方资产摘要，再按该摘要取清单。镜像不能提供信任依据。两条官方信息通道均不可用时停止检查。当前未配置独立的清单签名密钥。
3. [WinHTTP](../src/platform/windows/update_http.rs) 沿用系统代理和 TLS 校验，逐跳限制 HTTPS 来源、超时和体积，禁用自动身份验证和 Cookie。已知摘要的文件按 GitHub、`https://gh-proxy.com/`、`https://ghproxy.net/` 的顺序重试，后两者在完整 GitHub 下载链接前加前缀。没有可编辑地址。仅请求公开发布文件，不上传本机文件、路径、配置或程序摘要。
4. NSH 0.12.0 的 `Config::check`、`Download`、`delta::make` 和 `delta::apply` 负责更新判断、下载校验及差分构建和重建。只对原始 `mt.exe` 字节生成 Zstandard 补丁，不扫描同目录数据。版本与旧 EXE 摘要都须匹配。补丁必须小于完整程序，其目标摘要必须等于完整程序摘要。客户端限制重建缓冲区，复核长度和摘要。补丁不可用、传输或还原失败时重新获取完整程序。完整程序最大 128 MiB。下载与重建在后台内存中完成，取消不会替换程序。

## 替换与恢复

[Windows 更新助手](../src/platform/windows/update_install.rs)只在用户确认后启动。锁屏、未保存的设置、编辑中的手势或启动项、未完成的保存和配置传输会阻止重启。目录须可写，程序须名为 `mt.exe`，更新仅支持普通权限 Windows x64 GUI 进程。

- 临时目录位于程序旁的 `.mt-update-<随机值>`。助手是当前程序的副本，核对父进程、登录会话、私有管道、路径、文件身份与摘要。父进程正常退出后才以 `ReplaceFileW` 替换指定程序。只分发一个主程序。
- 新程序使用原路径与原数据根，以普通窗口方式启动并驻留托盘。助手要求就绪回执，并检查启动和剪贴板两个原生窗口可响应。新版无法启动或未按时就绪时，尝试恢复原程序并重新启动。不会覆盖期间出现的无关文件。
- 保留该次更新目录中的 `mt.exe.bak`。失败时检查同目录的 `failure.txt`，自动恢复失败时可在退出 MT 后核对备份与原版本，再将备份复制回原路径。不回滚或删除用户数据。新版数据格式变更须单独验证兼容与恢复。

## 验收

- `cargo test --locked --bin mt -- update:: update_http:: update_install::` 和 `cargo test --locked --example update_manifest` 覆盖清单、补丁、镜像、取消、损坏、占用、中文及空格路径、恢复和设置冲突。
- `cargo test --locked --bin mt -- --ignored offline_process_update --nocapture` 在临时目录运行测试程序副本，检查替换、回退、异常退出。先构建 Release 后可显式运行 `native_window_ready`，仅在临时数据根启动本机构建的隐藏面板，禁用剪贴板记录及更新检查。
- 显式运行 `local_exe_round_trip` 时由环境变量 `MT_UPDATE_OLD_EXE` 和 `MT_UPDATE_NEW_EXE` 指向两份不同的本机构建，仅在内存重建。联网测试 `public_release_metadata`、`public_mirror_checksums`、`check_current_release_metadata` 仅读取公开元数据及校验清单。
- 实际跨正式版本的在线更新、不同网络环境和跨版本数据兼容性仍需发布后独立验收。
