# vtplay 项目开发计划与路线图 (PLAN)

> **定位**：兼具现代终端图形协议（Kitty / Sixel）与字符点阵模式（Sextant / Half-block / Braille / ASCII）的轻量高性能终端视频播放器。

---

## 一、 当前基线（已完成至 v0.3.10+）

- **解耦架构**：
  - `src/app/` 拆分为 `mod.rs`（初始化/协议探测/列表协调）、`playback.rs`（播放主循环与布局同步）、`input.rs`（弹窗拦截与动作分发）、`render.rs`（Contain 布局、OSD 与字幕渲染）。
  - `src/core/` 采用独立 Demuxer + 视频解码 + 音频解码多线程管线与双向压缩包缓存。
  - `src/render/` 支持 Kitty（`t=s` shm / Base64 回退）、Sixel（DA1 探测与 6px band 对齐）、Sextant（2×3）、HalfBlock、Braille（2×4）、ASCII，以及四面体并行 3D LUT 滤镜和旋转/镜像变换。
  - `src/audio/` 支持 cpal/PulseAudio 输出延迟补偿与 WSOLA 变速不变调。
  - `src/tui/` 提供双栏启动器、双分类设置中心（播放器设置 / 按键配置）、右侧分屏列表、双语 i18n（`locales/*.cfg`）与 `[keys]` 自定义映射。
  - `src/subtitle.rs` 支持外挂 `.srt` 自动匹配、手动选择、拖入与时间轴微调。
- **工程约定**：遵循扁平控制流（早返回、`let ... else`）、闲置零开销、`cargo test` 全量校验与文档实事求是（详见 [AGENTS.md](AGENTS.md)）。

---

## 二、 近期优先计划（P0）

- [x] **`?` 快捷键帮助面板遮罩与滚动优化**
  - 为 `render_help_overlay` 增加完整的深色实心矩形弹窗框（上下边框 + 左右内边距 + 统一宽度的背景填充），彻底避免文字与底层视频画面混叠。
  - 支持 `↑` / `↓`（`j` / `k` / `PgUp` / `PgDn`）滚动查看全部快捷键，防止矮窗口下条目被截断。
  - 统一 `C`（LUT 菜单）与 `S`（字幕菜单）的实心边框弹窗风格。
- [x] **播放中 `:` 命令输入窗口**
  - 绑定 `:`（支持 `[keys]` 自定义）在播放画面上方弹出命令行输入条。
  - 复用 `event.rs` 的 `parse_action` 指令解析器（`seek`、`speed`、`volume`、`rotate`、`sub-delay`、`ab-loop` 等），并扩展 `:goto`、`:mode`、`:hwdec`、`:sub`、`:lut`、`:help` 等直达命令。
  - 支持 `Tab` 指令前缀补全、粘贴路径、`↑` / `↓` 翻看本次会话命令历史及执行结果提示。

---

## 三、 功能扩展计划（P1）

- [ ] **字幕格式与内嵌流扩展**
  - 支持 `.vtt` 与 `.ass` 纯文本台词解析。
  - 探索在解封装阶段提取 `.mkv` 等容器中的内嵌文本字幕流，减少手动外挂字幕成本。
- [ ] **当前帧截图保存**
  - 基于当前渲染帧（含旋转/镜像与 LUT 效果）提供快捷键或 `:screenshot` 导出 PNG 图片。
- [ ] **启动器与播放列表 `/` 搜索过滤**
  - 在本地文件浏览、历史记录及右侧分屏播放列表中支持按文件名关键字快速过滤。
- [x] **画面填充模式切换（`Contain` / `Cover` / `Stretch`）**
  - 为带黑边的宽屏/竖屏片源提供适应、裁剪铺满与拉伸铺满模式切换（`v` / `:fit`）。

---

## 四、 底层健壮性与长期演进（P2，按需推进）

- [ ] **精细看片辅助**：暂停态逐帧前进（Frame Step Forward）、指定画面区域裁剪（`:crop <w:h:x:y|off>` / `--crop`，用于去硬编码黑边或分屏源只看局部）、按影片持久化时间点书签（Bookmarks）。（局部放大与平移 Zoom & Pan 已通过 `w` / `:zoom` 完成）
- [ ] **测试补强**：补充针对 Seek 边界、EOF 排空、损坏媒体与无音频设备降级的集成测试。
- [ ] **高分辨率性能调优**：视实际测试反馈评估 `save_raw_frame` 生命周期优化、Sixel 超大窗口编码优化及 `--no-shm` 调试开关。
- [ ] **模块边界观察**：随交互逻辑继续增长时，按需评估拆分 `src/tui/playlist.rs` 与 `src/tui/settings.rs`。
