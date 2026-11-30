# 贡献指南 (Contributing Guide)

感谢关注 `termpv`！本项目为个人与 AI 协作维护的终端视频播放器，欢迎提 Issue、反馈实测问题或提交 PR。

---

## 1. 提交 Issue / 反馈问题

提交播放卡顿、音画不同步、终端渲染异常或按键问题时，请尽量附带以下信息：

1. **运行环境**：操作系统、终端模拟器名称（如 Kitty / Ghostty / Alacritty / tmux）、音频后端（PulseAudio / PipeWire / 蓝牙设备等）。
2. **复现步骤**：本地文件还是 HTTP/HTTPS 直链、是否执行了 Seek / 倍速 / 模式切换。
3. **调试日志**：使用 `-d`（或 `--log /path/to/log`）复现问题后附上相关日志片段。

---

## 2. 本地开发与提交前检查

### 系统依赖（Arch Linux 示例）

```bash
sudo pacman -S ffmpeg clang alsa-lib libpulse
```

### 提交 PR 前请确保通过

```bash
cargo fmt --check
cargo test
cargo build --release
```

---

## 3. 代码与文档约定

1. **保持模块职责清晰**：
   - 解复用与管线协调在 `src/core/pipeline.rs`；
   - 视频/音频解码工作线程分别在 `src/core/video_pipeline.rs`、`src/core/audio_pipeline.rs`；
   - 渲染后端与终端交互分别在 `src/render/`、`src/tui/`。
2. **文档与实现保持一致**：
   - 新增或修改 CLI 参数、快捷键、渲染模式时，同步更新 [README.md](README.md) 与 [KEYBINDINGS.md](KEYBINDINGS.md)。
   - 不要把尚未实现或仅作回退的占位选项写成“已完整支持”。
3. **注释风格**：
   - 注释聚焦“为什么这样写”和边界条件（例如并发状态、硬件延迟、FFmpeg Seek 行为），避免空泛描述。
4. **控制 PR 粒度**：
   - 单个 PR 尽量聚焦一个问题或一个独立功能，方便核对和回滚。
