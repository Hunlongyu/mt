---
name: MT
description: Windows 桌面工具的 HTML 界面原型
colors:
  ink: "#202632"
  ink-dark: "#eef1f6"
  muted: "#606b7c"
  muted-dark: "#b2bbcb"
  dim: "#748093"
  dim-dark: "#a7b1c2"
  surface: "#fff"
  surface-dark: "#2d313a"
  chrome: "#f4f6fa"
  chrome-dark: "#23262d"
  line: "#dee4ed"
  line-dark: "#464d59"
  hover: "#e8edf4"
  hover-dark: "#3c424d"
  accent: "#2367e8"
  accent-dark: "#80afff"
  tint: "#e8f0ff"
  tint-dark: "#334562"
  gold: "#df8d0c"
  gold-dark: "#ffc05c"
  cyan: "#009dc4"
  cyan-dark: "#43e8ff"
  violet: "#8054ed"
  violet-dark: "#bc96ff"
  pink: "#e93687"
  pink-dark: "#ff72bc"
  mint: "#00ae80"
  mint-dark: "#5df6b9"
  danger: "#c63043"
  danger-dark: "#ff929e"
typography:
  title:
    fontFamily: "Segoe UI Variable Text, Segoe UI, Microsoft YaHei UI, sans-serif"
    fontSize: "22px"
    fontWeight: 600
    lineHeight: 1.45
  body:
    fontFamily: "Segoe UI Variable Text, Segoe UI, Microsoft YaHei UI, sans-serif"
    fontSize: "14px"
    fontWeight: 400
    lineHeight: 1.45
  label:
    fontSize: "13px"
    fontWeight: 400
  app-name:
    fontSize: "12px"
    fontWeight: 400
    lineHeight: "14px"
  code:
    fontFamily: "Cascadia Code, Consolas, monospace"
    fontSize: "13px"
    lineHeight: 1.5
rounded:
  overlay: "8px"
  control: "4px"
  indicator: "3px"
spacing:
  grid-column: "4px"
  grid-row: "8px"
  grid-top: "10px"
  grid-bottom: "2px"
  history: "6px"
  inset: "8px"
  bar: "8px"
  panels: "26px"
  settings: "24px"
components:
  save:
    backgroundColor: "{colors.accent}"
    textColor: "{colors.surface}"
    typography: "{typography.label}"
    rounded: "{rounded.control}"
    padding: "0 14px"
  cancel:
    textColor: "{colors.ink}"
    typography: "{typography.label}"
    rounded: "{rounded.control}"
    padding: "0 14px"
  tool:
    size: "32px"
    textColor: "{colors.muted}"
    rounded: "{rounded.control}"
  field:
    backgroundColor: "{colors.surface}"
    textColor: "{colors.ink}"
    rounded: "{rounded.control}"
    padding: "4px 8px"
  category:
    rounded: "{rounded.control}"
    height: "32px"
    textColor: "{colors.muted}"
    typography: "{typography.label}"
  clip:
    backgroundColor: "{colors.surface}"
    textColor: "{colors.ink}"
    rounded: "{rounded.control}"
    padding: "11px 12px 8px"
---

# MT 界面规范

## Overview

**让内容和当前操作一眼可见**

本规范记录 MT 的 HTML 原型及对应的 [NSH 原生面板](src/ui.rs)。面板优先展示历史记录、启动项和可调整的设置。选中、悬停和键盘焦点各有独立反馈。

- 用图标和短标签就地操作。
- 用位置变化说明筛选、重排和分类切换的结果。
- 启动分类默认整页推移、0.5×。整页推移时两页首尾相接，覆盖滑入时旧页静止，共享轴滑移时新旧内容沿同一方向短滑并渐隐渐显，淡出淡入时只改变明暗。网格不缩放、不回弹，底栏位置固定。「仅指示线」保留底部指示线滑动，网格立即就位。速度可选 0.5×、0.75× 和 1×，选择「无动画」时禁用速度。

## Colors

蓝色标记当前项和主操作，收藏单独用金色，删除悬停和错误用红色。 深色使用同名 `-dark` 值。两套主题都以内容底色和侧栏底色区分层级，选中记录的序号颜色由正文色与强调色混合。

## Typography

系统字体用于正文和控件，等宽字体只用于代码。启动项名称与序号用 12px，时间用等宽数字，长文本摘要最多三行。

## Layout

[主视图](prototypes/index.html)的两个面板从内容开始，底部文字标签高 32px。剪贴板为 344 × 516px，宽高比 2∶3。启动面板默认 320 × 516px，宽高比接近黄金比例。网格行列变化时按内容调整尺寸。可用宽度不足时面板换行。设置默认 800 × 600px，支持调整大小。窗口宽度小于 720px 时，左侧栏从 168px 收为 60px，只显示带提示的图标。右侧内容独立滚动，标题和底部 60px 操作区保持可见。

## Elevation & Depth

窗口、菜单与浮动预览使用同一组双层阴影。列表和设置行通过底色、间距或细分隔线组织内容。

## Shapes

遵循 [Windows 11 圆角规范](https://learn.microsoft.com/zh-cn/windows/apps/design/signature-experiences/geometry#rounded-corners)。窗口、对话框、菜单和浮层共用 8px 圆角（`--radius-overlay`），卡片、列表项、按钮和输入控件共用 4px 圆角（`--radius-control`）。开关、圆形滑块和分类指示线保留各自形状。

启动面板空槽无边框，鼠标进入整格时显示加号和手形光标，格间留白保持箭头。键盘聚焦或拖放落点用浅底色和加号提示。其他按钮的键盘焦点使用 2px 强调色轮廓。

## Components

- [剪贴板](prototypes/desktop.css)的文本、图片、文件和收藏筛选放在底部。初始显示全部记录，四个标签均不选中。选中后与启动面板共用蓝色文字、18px 行高和 3px 高的底部指示线。再次点击同一标签时取消筛选，收起指示线。搜索原位替换底栏，历史列表高度保持不变。
- [启动面板](prototypes/launcher.js)每个分类只显示一页。默认 4 列 6 行，共 24 个 73 × 72px 的槽位。列间距 4px，行间距 8px，网格内边距上 10px、下 2px、左右各 8px。网格下方直接接分类栏，切换分类时网格位置不变。
- 原生窗口宽度为 16 + 76 × 列数，高度为 36 + 80 × 行数，均为逻辑像素。拖边保持对边不动，拖角可同时增减行列。各分类缩窄时优先移除最靠右的全空列，降低高度时优先移除最靠下的全空行，保持其余行列顺序。仍越界的项目依次放入本分类和其他分类的空槽。拉宽和拉高分别在右侧和底部补充空槽。网格无滚动条。滚轮在整个启动面板内循环切换分类，拖动启动项时也可切换。
- 图标基准 38px，细长图形略放大，实心方块略缩小。图标与下方名称相隔 4px，按实际行数整体居中。名称最多两行。启动项和分类名称被省略时才提示全文。原生提示优先在下方，空间不足时改到上方。
- 操作通知在来源面板内水平居中，下沿与 32px 底栏间隔 12px。设置通知位于底部操作区上方。普通通知显示 1.7 秒，带撤销的通知显示 4.4 秒，各面板独立更新。启动演示收起面板后，仍以原面板底部为定位基准。
- 右键空槽或面板留白，在“悬浮效果”中切换粒子和柔和底色。设置页的两个选项等宽排列。鼠标悬浮与键盘选中启动项均使用当前效果并强调名称，不描边。按下与拖放时让位给操作反馈。
- 锁屏的「文字与样式」页使用黑底居中预览，随输入、字形、字号和颜色即时更新。预览标题行右侧依次为「全黑模式」和「恢复默认」。空文案时居中显示解锁提示，填写文字后以 14px 常规浅灰字在文案下方显示解锁提示。开启全黑模式时，预览区显示纯黑，收起下方文字控件，保留已设置的文字与样式。
- 方向键、Home、End 和 Tab 导航时只高亮键盘选中的槽位。指针静止时不抢回高亮，移动鼠标或滚轮切换分类后由指针接管。同一图标保持高亮时不重播粒子。
- 滚轮切换分类时按指针所在槽位更新悬浮效果。指针不动也会触发新图标的效果，空槽显示加号，网格间隙和底栏不触发图标效果。拖放期间只显示落点反馈。
- 左键按住图标时记录来源分类与槽位。移动满 6 个逻辑像素或首次纵向滚轮均可开始拖放。滚轮先进入拖放再切换分类，原图标持续跟随指针，即使同位置变成空槽也不打断。仅按下后在原槽松手且未进入拖放时才执行单击。
- 粒子底光优先根据图标外沿颜色选色。彩色外沿用对比色，白边用主题蓝，黑边用更亮的青色。单色图标随主题切换时，底光跟随实际显示的边缘颜色。底光只绘制在图标后方，保持图标原色。
- 粒子使用青、紫、粉、薄荷绿、金和强调蓝。每次移入都重新打乱配色，在图标周围分区随机选择散射方向、距离、粒径和时序，避开下方名称。悬停时图标保持原大小，短光线和彩点从图标背后错时散开，约 800ms 后留下 8 颗静态彩点。在同一启动项的图标与文字之间移动不重播，移出即清除。减少动态效果时只显示静态彩点。
- [设置](prototypes/settings.css)的主题缩略图同时展示明暗与选中状态。控件右对齐，切换页签时保留下方操作栏。底部依次为「取消」「应用」「保存」，仅「保存」使用强调色。没有改动或正在保存时，「应用」置灰。
- 设置侧栏展开时直接显示分类名，不弹出重复提示。折叠为图标时，悬停或键盘聚焦才在对应图标右侧显示名称，提示使用不透明底色和细边框，展开时立即收起。
- 剪贴板和鼠标手势设置共用等宽分段标签栏，高 36px，内边距和间距均为 3px。选中项用独立底色和加粗强调文字，悬停和键盘焦点覆盖整段。主面板底栏保留原有指示线。

## Do's and Don'ts

- 保留可访问名称、键盘焦点和长内容预览。
- 系统要求减少动态效果时直接显示最终状态。
- 不要在操作界面加入设计说明、宣传语或重复副标题。
- 不要让装饰动画打断连续操作。
