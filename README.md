# MT

[![最新正式版](https://img.shields.io/github/v/release/Hunlongyu/mt?label=%E6%AD%A3%E5%BC%8F%E7%89%88&color=0e9179)](https://github.com/Hunlongyu/mt/releases/latest)
[![所有版本的附件下载总次数](https://img.shields.io/github/downloads/Hunlongyu/mt/total?label=%E4%B8%8B%E8%BD%BD%E6%AC%A1%E6%95%B0&color=2563eb)](https://github.com/Hunlongyu/mt/releases)

MT 是一款 Windows x64 桌面工具。用快捷键在鼠标旁打开启动面板，在输入光标旁调出剪贴板历史。鼠标手势和锁屏按需开启，四项功能都在同一个设置窗口里管理。

**[下载 mt.exe](https://github.com/Hunlongyu/mt/releases/latest/download/mt.exe)** · [正式版与校验文件](https://github.com/Hunlongyu/mt/releases/latest) · [使用指南](docs/usage.md)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/mt-panels-dark.png">
  <img src="docs/images/mt-panels-light.png" alt="MT 实际界面截图，左侧为启动面板，右侧为剪贴板历史，使用示例数据">
</picture>

## 开始使用

下载 `mt.exe` 后直接运行。MT 驻留在系统托盘，单击图标打开启动面板，右键打开设置或退出。

| 默认快捷键 | 操作 |
| --- | --- |
| `Alt+Space` | 打开或收起启动面板 |
| `Alt+C` | 打开或收起剪贴板历史 |
| `Ctrl+F` | 搜索当前面板 |
| `Ctrl+,` | 在面板内打开设置 |
| `Esc` | 退出搜索或收起面板 |
| `Alt+L` | 启用锁屏后遮挡屏幕 |

**剪贴板默认记录启动后复制的内容。** 历史内容加密保存在本机，密钥由当前 Windows 账户保护。可以在托盘右键菜单中暂停记录，或在设置中关闭剪贴板。

## 启动面板

- 把程序、文件、文件夹或快捷方式拖进空槽，也可以右键选择「从运行中的程序添加」。
- 直接输入名称、拼音或首字母搜索。按 `Enter` 打开，按 `Ctrl+Enter` 定位到网格中的图标。
- 滚动滚轮切换分类。按住图标滚到目标分类，松手即可移动。拖入文件时，在底部分类上停留片刻即可切换。
- 在「设置 → 启动面板 → 布局与外观」调整行列、悬浮效果和分类动画。默认使用整页推移、0.5 倍速，修改时可在旁边的真实面板预览。

## 剪贴板

- 按文本、图片、文件或收藏筛选，再点一次取消。按 `/` 搜索，按方向键选择记录。
- 悬停或按住空格预览长文和图片。滚轮浏览历史，`Ctrl+滚轮` 或鼠标侧键滚动预览。
- 双击或按 `Enter` 回贴，`Shift+Enter` 只贴纯文本。按 `F` 收藏，按 `T` 置顶。
- 在「设置 → 剪贴板 → 历史数据」备份或恢复记录。「清理普通记录」会保留收藏和置顶。

## 鼠标手势与锁屏

两项功能默认关闭。可以先在「设置 → 鼠标手势 → 试画」用左键画出手势，查看匹配的动作。启用后默认用右键触发，支持为不同程序指定规则。

锁屏可以显示自定义文字或全黑画面。它只遮挡屏幕，保护 Windows 登录会话请使用 `Win+L`。

## 更新与构建

在「设置 → 关于 MT」检查更新。MT 默认在启动时和之后每 24 小时检查正式版，下载后由你确认重启。也可以在该页关闭自动检查。

项目使用 Rust 2024 和 NSH。安装 Rust MSVC 工具链、Visual Studio C++ 构建工具和 Windows SDK 后，运行 `cargo build --release --locked`。输出为 `target/release/mt.exe`。

[本地构建与测试](docs/development.md) · [数据与备份](docs/system-integration.md) · [发布流程](docs/releasing.md) · [MIT 许可](LICENSE) · [第三方声明](THIRD_PARTY_NOTICES.md)
