# 命令行参数与启动配置手册 (`vtplay`)

本文档列出 `vtplay` 全部已实现的命令行参数、选项优先级及常见启动用法。

---

## 1. 命令格式

```text
vtplay [OPTIONS] [FILE]
```

不传 `[FILE]` 直接运行 `vtplay`，将进入基于 `ratatui` 的交互式 TUI 启动器（支持网络直链输入、双栏本地文件浏览与队列管理、播放历史续播、图形化设置）。

---

## 2. 参数明细（对应 `src/config.rs`）

| 参数 | 短选项 | 取值 / 类型 | 默认值 | 说明 |
| :--- | :--- | :--- | :--- | :--- |
| `[FILE]` | - | 路径或 URL | 无（进启动器） | 本地媒体文件路径、目录或 `http://` / `https://` / `rtsp://` / `rtmp://` 直链 |
| `--start` | - | `<SECONDS>` (`f64`) | 无 | 从指定秒数开始播放（可用于跳过片头或手动续播） |
| `--mode` | `-m` | `auto` / `kitty` / `sixel` / `sextant` / `half-block` / `braille` / `ascii` | 跟随配置（初始 `auto`） | 初始渲染模式；`sixel`/`kitty` 不支持时自动提示并回退 |
| `--filter` | `-f` | `original` / `noir-bw` / `custom-hue` | `original` | 初始内置色彩风格滤镜（播放中可按 `c` 轮换，含 `~/.config/vtplay/luts/*.cube`） |
| `--lut` | - | `<FILE>` | 无 | 直接加载指定路径的外部 `.cube` 3D LUT 调色文件 |
| `--sub` | - | `<FILE>` | 无 | 加载指定路径的外部 `.srt` 字幕文件（未指定时自动匹配同目录同名字幕） |
| `--rotate` | - | `0` / `90` / `180` / `270` | 跟随配置（初始 `0`） | 初始画面顺时针旋转角度 |
| `--flip-h` | - | 开关 | `false` | 初始开启水平镜像翻转 |
| `--flip-v` | - | 开关 | `false` | 初始开启垂直翻转 |
| `--volume` | - | `<VOLUME>` (`f32`) | 跟随配置（初始 `1.0`） | 初始音量（范围 `0.0` ~ `2.0`） |
| `--mute` | - | 开关 | `false` | 静音启动 |
| `--loop` | `-l` | 开关 | `false` | 循环播放当前媒体 |
| `--no-audio` | - | 开关 | `false` | 禁用音频输出（无声视频或仅测画面时使用，时钟回退单调时钟） |
| `--hwdec` | - | `auto` / `vaapi` / `cuda` / `vulkan` / `no` | 跟随配置（初始 `auto`） | 硬件解码偏好；`auto` 按顺序探测可用硬件驱动，不可用或编码不支持时自动回退 CPU 软解 |
| `--no-hwaccel` | - | 开关 | `false` | 强制禁用硬件加速（等价于 `--hwdec no`） |
| `--cache-mb` | - | `<MB>` (`usize`) | 跟随配置（网络 `128`，本地 `24`） | 临时指定前向数据包缓存上限（`8 ~ 2048` MB） |
| `--max-fps` | - | `<FPS>` (`u32`) | 跟随配置（初始 `0` 不限） | 渲染输出最大帧率上限（`10 ~ 120`，仅抽帧跳过渲染，不影响播放速度） |
| `--debug` | `-d` | 开关 | `false` | 启用调试日志，默认写入当前目录 `vtplay.log` |
| `--log` | - | `<LOG_FILE>` | 无 | 将调试日志输出到指定文件路径（隐含开启日志） |
| `--dump-config` | - | 开关 | `false` | 打印默认配置模板（`config.toml`，含 `[keys]` 默认映射示例）并退出 |
| `--help` | `-h` | - | - | 显示命令行帮助 |
| `--version` | `-V` | - | - | 显示版本号 |

---

## 3. CLI 参数与 `config.toml` 优先级

1. **所有命令行参数均为一次性覆盖**：通过命令行显式传入的 `--hwdec`、`--no-hwaccel`、`--mode`、`--filter`、`--volume` 等参数（哪怕显式传入与默认值相同的 `--mode auto`、`--volume 1.0`、`--hwdec auto`）仅对本次启动生效，不会覆盖 `~/.config/vtplay/config.toml`（带 `--hwdec` / `--no-hwaccel` 启动时，播放中按 `h` 切换也仅在本次会话临时生效）。
2. **未传 `--mode` / `--volume` / `--hwdec` 时**：自动沿用 `~/.config/vtplay/config.toml` 中的持久化配置。
3. **自定义键位与 OSD 外观**：
   - 全部由 `~/.config/vtplay/config.toml` 控制（详见 [KEYBINDINGS.md](KEYBINDINGS.md)），未列出的项目自动沿用内置默认值。

---

## 4. 常用场景示例

```bash
# 1. 打开 TUI 启动器
vtplay

# 2. 播放网络直链，启用 Kitty 协议并从 120 秒起播
vtplay "https://example.com/video.mp4" -m kitty --start 120

# 3. 指定半块渲染 + 禁用硬解（纯 CPU 软解）
vtplay /path/to/video.mp4 -m half-block --hwdec no

# 4. 指定 VA-API 硬解并输出调试日志到 /tmp/vtplay.log
vtplay /path/to/video.mp4 --hwdec vaapi --log /tmp/vtplay.log

# 5. 导出默认配置文件模板
vtplay --dump-config > ~/.config/vtplay/config.toml
```

配合 `yazi` 原位播放（`~/.config/yazi/yazi.toml`，Yazi 25+/26+ 语法）：

```toml
[opener]
play = [
  { run = 'vtplay %s', block = true, for = "unix", desc = "Play in terminal (vtplay)" },
]
```
