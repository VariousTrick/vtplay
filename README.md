<p align="center">
  <img src="assets/vtplay.svg" width="96" alt="vtplay logo" />
</p>

<h1 align="center">vtplay</h1>

基于 Rust 与 FFmpeg 的终端视频播放器，支持 Kitty 图形协议及多种终端字符渲染模式，适合在本地终端、SSH 远程会话或搭配 `yazi` 等终端文件管理器原位播放视频。

> **说明**：本项目由作者与 AI 协作开发。如果你介意或不喜欢 AI 参与编写的代码与文档，可以忽略或不使用本项目。

---

## 当前能力与边界（实事求是）

### 已实现
- **多渲染后端与热切换（`m` 键）**：
  - **Kitty 图形协议**：支持启动时通过 `a=q` 探测 POSIX 共享内存传输（`t=s`），支持时通过 `/dev/shm` 传递原始 RGB24 帧以避开 Base64 编码与大量 PTY 文本写入；不支持时自动回退 Base64（`t=d` / `a=T`）。
  - **Sixel 协议**：支持启动期 DA1（`\x1b[c`）能力探测，支持时以 216 色有序抖动 + RLE 编码输出像素图；不支持时快捷键轮切自动跳过，显式指定 `-m sixel` 时提示并回退 `HalfBlock`。
  - **24-bit TrueColor 六分块（`Sextant` 2×3，实验性）**：基于 Unicode 13.0 六分块与按亮度阈值双色分组，每字符格编码 6 个子像素（子像素密度为半块的 3 倍；依赖终端内置绘制或 Unicode 13.0 字体支持，缺字时可能显示方框）。
  - **24-bit TrueColor 半块（`▀`）**：每字符格上下 2 像素，兼容绝大多数终端、tmux 与远程 SSH。
  - **24-bit TrueColor 盲文点阵（`Braille` 2×4，实验性）**：结合 Bayer 有序抖动，单字符格编码 8 个子像素（每字符格共享单一前景色）。
  - **ASCII 灰度字符**：基于亮度映射的基础字符模式。
- **三线程解耦播放管线**：
  - 独立解复用、视频解码、音频按需解码线程（支持本地文件与 HTTP/HTTPS/RTSP/RTMP 直链，按需 HTTP Range 请求）。
  - 缓存机制：视频侧在内存保留近期已读数据包（前向与回看缓存均可在 `config.toml` / `--cache-mb` 自由配置，默认网络流前向 `128MB`、本地 `24MB`；回看 `64MB`，本地限制在 `32MB` 内），在已缓存区间内跳转可直接定位关键帧。
- **音频与变速**：
  - 基于 `cpal`（PulseAudio）输出，结合回调时间戳补偿硬件/蓝牙输出延迟；支持 WSOLA 变速不变调（`0.20x` ~ `4.00x`）。
- **硬件与软件解码切换**：
  - 支持 `--hwdec <auto|vaapi|cuda|vulkan|no>`（默认 `auto` 自动探测本机硬件驱动，不支持或失败时自动回退 CPU 软解，也可按 `h` 键在播放中实时切换，并在 `o` 诊断面板显示当前 `H/W` / `S/W` 状态）。
- **TUI 交互与辅助功能**：
  - 无参数启动进入基于 `ratatui` 的交互式 TUI 启动器（支持目录浏览与右栏待播队列增删、URL 输入、播放历史与断点续播、图形化设置）。
  - 右侧分屏播放列表（`p` 键）、A-B 片段循环（`l` 键）、时间输入精确跳转（`g` 键）、画面旋转与水平/垂直镜像（`r` / `M` / `V` 键）、内置高反差黑白与可配置拧色滤镜 + `~/.config/vtplay/luts/*.cube` 外部 3D LUT 按需懒加载与列表选择（`c` / `C` 键）、外挂 `.srt` 字幕（自动匹配 / `--sub` / `S` 键选轨 / `s` 键开关 / `z`/`Z` 按 100ms 微调，Kitty 下支持自定义像素字体与字号，无字幕零开销）、终端拖放路径/URL 直接播放、TOML 自定义键位与外观（`~/.config/vtplay/config.toml`）。
  - RAII 终端守卫：正常退出、`Ctrl+C` 或 Panic 时自动恢复备用屏与光标状态。

### 当前限制（未实现）
- **仅定位为终端视频播放器/预览器（不支持纯音频）**：未包含视频流的纯音频文件（如 `.mp3`/`.flac`）无法播放。
- **暂不支持内嵌字幕 / ASS 特效 / VTT、HDR 色调映射与多音轨切换**：目前外挂字幕仅支持 `.srt` 格式，尚未接入 MKV/MP4 内嵌字幕流、ASS/VTT、HDR→SDR 映射与音轨选择。
- **错误诊断与序列化**：历史记录/收藏夹仍使用轻量手写解析，部分 I/O 失败会静默回退为空状态。

---

## 安装与构建

### Arch Linux (AUR)

```bash
yay -S vtplay
# 或
paru -S vtplay
```

### 从源码编译（Arch Linux 为例）

```bash
sudo pacman -S ffmpeg clang alsa-lib libpulse
git clone https://github.com/VariousTrick/vtplay.git
cd vtplay
cargo test
cargo build --release
# 编译产物位于 target/release/vtplay
```

---

## 快速开始

```bash
# 无参数启动交互式 TUI 启动器
./target/release/vtplay

# 播放本地文件或 FFmpeg 支持的媒体直链
./target/release/vtplay /path/to/video.mp4
./target/release/vtplay "https://example.com/video.mp4"

# 指定渲染模式、禁用硬解或从指定秒数起播
./target/release/vtplay /path/to/video.mp4 -m half-block --hwdec no --start 120
```

> **💡 播放 HDR 视频画面发灰？**
> 终端与终端图形协议目前仅支持 8-bit SDR 显示。遇到 HDR10（PQ / BT.2020）片源发灰时，可直接套用外部 `HDR-to-SDR` `.cube` 3D LUT（推荐从 [HDR-to-SDR-LUTs_YouTube](https://github.com/Animesh-Does-Code/HDR-to-SDR-LUTs_YouTube) 获取，例如 `1000nits_HDR-to-SDR.cube` 放入 `~/.config/vtplay/luts/`），随后在命令行加 `--lut ~/.config/vtplay/luts/1000nits_HDR-to-SDR.cube` 或播放中按 `C` 键选择即可（切回普通 SDR 片源时按 `c` 恢复「原画」）。

完整命令行参数、优先级与 `yazi` 原位播放配置请查阅 **[CLI.md](CLI.md)**，全部快捷键与 `config.toml` 自定义说明请查阅 **[KEYBINDINGS.md](KEYBINDINGS.md)**。

---

## 相关文档

- 命令行参数与优先级完整手册：[CLI.md](CLI.md)
- 快捷键与 `config.toml` 配置：[KEYBINDINGS.md](KEYBINDINGS.md)
- 架构设计与本地构建说明：[DEVELOPMENT.md](DEVELOPMENT.md)
- 开发中遇到的实际问题与排障记录：[ENGINEERING_NOTES.md](ENGINEERING_NOTES.md)
- 版本变更记录：[CHANGELOG.md](CHANGELOG.md)
- 后续待办计划：[PLAN.md](PLAN.md)
- 贡献指南：[CONTRIBUTING.md](CONTRIBUTING.md)

---

## 目录结构

```text
src/
├── main.rs                  # CLI 解析、日志初始化与异常恢复入口
├── app/
│   ├── mod.rs               # App 初始化、协议探测与播放列表外层生命周期
│   ├── playback.rs          # 单曲播放主循环、布局同步与音画调度
│   ├── input.rs             # 弹窗键盘拦截、拖拽导入与快捷键分发
│   └── render.rs            # Contain 布局计算、OSD/浮层与外挂字幕渲染
├── config.rs                # CLI 参数与 RenderMode 定义
├── error.rs                 # VtplayError 错误类型
├── subtitle.rs              # 外挂 .srt 字幕解析、CJK 避头尾换行与 PTS 同步
├── audio/
│   ├── decoder.rs           # FFmpeg 音频解码与 SwrContext 重采样
│   ├── player.rs            # cpal/PulseAudio 输出、延迟统计与 Seek 重置
│   └── wsola.rs             # WSOLA 变速不变调处理器
├── core/
│   ├── demuxer.rs           # FFmpeg 解封装与视频关键帧向后寻址
│   ├── decoder.rs           # FFmpeg 视频解码与 libswscale 缩放
│   ├── clock.rs             # 主时钟与音画差值评估
│   ├── pipeline.rs          # 三线程解复用协调器
│   ├── video_pipeline.rs    # 视频包缓存与关键帧跳转工作线程
│   └── audio_pipeline.rs    # 音频压缩包缓存与按需解码工作线程
├── render/
│   ├── mod.rs               # 终端探测与渲染后端分发
│   ├── buffer.rs            # RgbFrame 帧结构
│   ├── filter.rs            # 33x33x33 3D LUT 定点三线性插值滤镜
│   ├── kitty.rs             # Kitty 协议（t=s 共享内存 / Base64 回退）
│   ├── sixel.rs             # Sixel 216色 RLE 渲染与 DA1 能力探测
│   ├── sextant.rs           # TrueColor 2x3 Unicode 六分块渲染
│   ├── halfblock.rs         # TrueColor 半块渲染
│   ├── braille.rs           # TrueColor 2x4 盲文点阵渲染
│   └── ascii.rs             # ASCII 灰度渲染
└── tui/
    ├── guard.rs             # RAII 终端 Raw Mode / Alternate Screen 守卫
    ├── event.rs             # 键盘事件排空、按键映射与拖放解析
    ├── osd.rs               # 底部控制条、左上角诊断面板与气泡提示
    ├── pixel_osd.rs         # Kitty 模式下的 fontdue 像素 Toast 渲染
    ├── launcher.rs          # 无参数 TUI 启动器状态与交互逻辑
    ├── launcher_ui.rs       # 基于 ratatui 的启动器纯 UI 视图层
    ├── playlist.rs          # 右侧分屏播放列表
    ├── settings.rs          # config.toml 与收藏夹管理
    ├── text_width.rs        # 基于 unicode-width 的显示列宽对齐工具
    └── history.rs           # 播放历史与断点记录
```

---

## 许可

[MIT License](LICENSE)
