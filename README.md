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
  - **24-bit TrueColor 半块（`▀`）**：每字符格上下 2 像素，兼容绝大多数现代终端、tmux 与远程 SSH。
  - **24-bit TrueColor 盲文点阵（`Braille` 2×4）**：结合 Bayer 有序抖动，单字符格编码 8 个子像素。
  - **ASCII 灰度字符**：基于亮度映射的基础字符模式。
- **三线程解耦播放管线**：
  - 独立解复用、视频解码、音频按需解码线程（支持本地文件与 HTTP/HTTPS/RTSP/RTMP 直链，按需 HTTP Range 请求）。
  - 缓存机制：视频侧在内存保留近期已读数据包（网络流总缓冲上限 500MB，视频后向缓存 150MB，音频压缩包回看缓存 30MB），在已缓存区间内跳转可直接定位关键帧。
- **音频与变速**：
  - 基于 `cpal`（PulseAudio）输出，结合回调时间戳补偿硬件/蓝牙输出延迟；支持 WSOLA 变速不变调（`0.20x` ~ `4.00x`）。
- **硬件与软件解码切换**：
  - 支持 `--hwdec <auto|vaapi|cuda|vulkan|no>`（默认 `auto` 自动探测本机硬件驱动，不支持或失败时自动回退 CPU 软解，也可按 `h` 键在播放中实时切换，并在 `o` 诊断面板显示当前 `H/W` / `S/W` 状态）。
- **TUI 交互与辅助功能**：
  - 无参数启动进入基于 `ratatui` 的交互式 TUI 启动器（支持目录浏览与右栏待播队列增删、URL 输入、播放历史与断点续播、图形化设置）。
  - 右侧分屏播放列表（`p` 键）、A-B 片段循环（`l` 键）、时间输入精确跳转（`g` 键）、7 种 3D LUT 色彩风格滤镜（`c` 键）、终端拖放路径/URL 直接播放、TOML 自定义键位与外观（`~/.config/vtplay/config.toml`）。
  - RAII 终端守卫：正常退出、`Ctrl+C` 或 Panic 时自动恢复备用屏与光标状态。

### 当前限制与占位项（未实现）
- **Sixel 渲染未实现**：`RenderMode::Sixel` 目前为占位枚举，选择 `sixel` 时会回退到 `HalfBlock` 半块渲染。
- **暂不支持字幕与多音轨切换**：尚未接入 SRT/ASS 字幕渲染与音轨选择。
- **错误诊断与序列化**：历史记录/收藏夹仍使用轻量手写解析，部分 I/O 失败会静默回退为空状态。

---

## 环境依赖与构建

### 系统依赖（Arch Linux 为例）

```bash
sudo pacman -S ffmpeg clang alsa-lib libpulse
```

### 编译与测试

```bash
cd /home/arch/Downloads/vscode/vtplay
cargo test
cargo build --release
# 编译产物位于 target/release/vtplay
```

---

## 命令行参数（对应 `src/config.rs`）

```text
vtplay [OPTIONS] [FILE]
```

| 参数 | 说明 |
| :--- | :--- |
| `[FILE]` | 媒体文件路径或 URL；留空时打开交互式 TUI 启动器 |
| `--start <SECONDS>` | 指定起始播放时间（秒） |
| `-m, --mode <MODE>` | 初始渲染模式：`auto` / `kitty` / `sixel`（回退半块）/ `half-block` / `braille` / `ascii` |
| `-f, --filter <FILTER>` | 初始 3D LUT 色彩滤镜：`original` / `skin-glow` / `sin-city-red` / `cyber-blue` / `noir-bw` / `teal-orange` / `custom-hue` |
| `--volume <VOLUME>` | 初始音量（`0.0` ~ `2.0`，默认 `1.0`） |
| `--mute` | 静音启动 |
| `-l, --loop` | 循环播放 |
| `--no-audio` | 禁用音频输出 |
| `--hwdec <MODE>` | 硬件解码：`auto` / `vaapi` / `cuda` / `vulkan` / `no`（默认 `auto`） |
| `--no-hwaccel` | 强制禁用硬件加速（等价于 `--hwdec no`） |
| `-d, --debug` | 启用调试日志（默认写入 `vtplay.log`） |
| `--log <LOG_FILE>` | 自定义调试日志输出路径 |

常见示例：

```bash
# 无参数启动 TUI 启动器
./target/release/vtplay

# 播放本地文件或网络直链
./target/release/vtplay /path/to/video.mp4
./target/release/vtplay "https://example.com/video.mp4"

# 指定半块模式并从 120 秒开始播放
./target/release/vtplay /path/to/video.mp4 -m half-block --start 120
```

配合 `yazi` 原位播放（`~/.config/yazi/yazi.toml`）：

```toml
[opener]
play = [
  { run = 'vtplay "$@"', block = true, desc = "Play in terminal (vtplay)" },
]
```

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
├── app.rs                   # 主播放循环、帧调度、输入处理与模式切换
├── config.rs                # CLI 参数与 RenderMode 定义
├── error.rs                 # VtplayError 错误类型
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

MIT License
