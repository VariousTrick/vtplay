# 开发问题记录与排障笔记 (Engineering Notes)

本文记录 `vtplay` 开发过程中实际踩过的底层坑、根因定位过程与取舍，方便后续维护时避坑，也坦诚说明当前版本的已知工程短板。

---

## 1. Seek 后音画严重不同步（尤其在蓝牙耳机/助听器上）

- **现象**：本地与网络视频刚起播时音画完全同步，但执行几次 Seek 后，声音与画面明显错开（有时延迟达到数百毫秒甚至数秒）。
- **定位与根因**：
  1. **高延迟音频设备未计入硬件缓冲**：蓝牙 A2DP 输出设备（实测 PulseAudio 下 `hw_latency_us` 约 `170ms ~ 340ms`）在 `cpal` 回调消费采样后并不会立刻发声。原先 `AudioPlayer::current_pts()` 只按已消费采样数计算，忽略了 `OutputCallbackInfo::timestamp()` 的播放延迟。
  2. **Seek 后音频重建流与状态耦合**：此前视频与音频逻辑混在同一个大文件里，缓存跳转时先由 `SnapTo` 重建一次音频流，首包解码又触发一次 `seek_to` 重建流，且未核对解码后的 `AudioFrame::pts()`。
  3. **音频缓存方式**：早期直接缓存大量已解码 PCM，在长视频和变速下内存与时间戳维护复杂。
- **解决**：
  - 将视频与音频工作线程拆分为独立的 `src/core/video_pipeline.rs` 与 `src/core/audio_pipeline.rs`。
  - 音频侧改为缓存压缩包（30MB 历史）并只保留约 1.5s 已解码 PCM 水位；每次 Seek 仅重建一次硬件流，通过 `AudioDecoder::decode_packet_with_pts` 取真实帧 PTS 调用 `AudioPlayer::set_base_pts` 校准基准，`AudioDecoder::flush()` 同步重置 `SwrContext`。

---

## 2. 向后 Seek 卡在原地、退不回更早时间点

- **现象**：视频关键帧间隔约 16.67 秒；在已经缓存的片段中连续按 `-5s` 时，画面反复弹回同一个关键帧（如 `101.467s`）；跨出缓存触发 `HardSeek` 后也经常弹回 `151.467s`。
- **定位与根因**：
  1. `earliest_cache_pts` 记录的是缓存队列最前端的**任意包**（可能是 P/B 帧），而真正能独立解码的第一个关键帧在十多秒之后。向后按 `-5s` 时误判“命中缓存”，但缓存里找不到更早的关键帧，只能退回 `best_after`，永远不会触发 `HardSeek`。
  2. `Demuxer::seek` 原先使用 `input_ctx.seek(target_ts, ..target_ts)`（默认 `stream_index = -1`）。在部分 MP4/网络流下，FFmpeg 会对齐到音频包位置（音频包几乎都是 keyframe），结果落在两个视频关键帧中间，视频解码器丢弃无参考帧的 P/B 帧后直接跳到了下一个视频关键帧。
- **解决**：
  - `video_pipeline.rs` 改为只追踪缓存中**最早可解码关键帧**的 PTS（未收到关键帧前记为 `INFINITY`），并收紧缓存内向后选帧阈值（`ap < current_pts - 1.0`）。
  - `Demuxer::seek` 优先按 `video_stream_index` 调用 `av_seek_frame(..., AVSEEK_FLAG_BACKWARD)` 直接向后寻址视频关键帧。
- **已知边界**：如果从视频中间（如 `2:50`）起播再往 `2:50` 之前回跳，因为内存缓存只记录已访问区间，必然触发 `HardSeek` 重新发起 HTTP Range 请求，等待耗时取决于网络延迟。

---

## 3. Kitty 传输性能与共享内存（`t=s`）边界

- **问题**：传统 Base64 模式每帧都会让 RGB24 数据膨胀 33%，切成 4KB 分块写入 PTY，高分辨率或大窗口下终端解析与 PTY 吞吐压力很大。
- **处理**：在 `src/render/kitty.rs` 中接入了启动期 `a=q` 探测与 POSIX `shm_open`（`t=s`）路径。
- **准确理解**：这种方式**省去了 Base64 编码和 PTY 大流量文本写入**，但每一帧依然需要将系统内存中的 `RGB24` 拷贝到 `/dev/shm` 共享内存段，并由终端读取后再上传 GPU，并非桌面渲染器意义上的“显存零拷贝”。

---

## 4. 终端 Raw Mode 与外部库输出污染

- **终端输入卡死**：方向键等转义序列在快速连按时会在 stdin 积压，单次 `poll` 只消费一个事件会导致按键延迟持续累积；通过 `src/tui/event.rs` 的非阻塞排空机制解决。
- **底层日志顶滚画面**：FFmpeg 在 Seek/Flush 时可能向 `stderr` 输出信息，在 Alternate Screen 下会破坏终端排版；通过提高日志控制级别并配合 `BufWriter` 集中刷新缓解。

---

## 5. Foot 终端 Sixel 缩放滚屏、窄字体比例失真与旋转残影

- **现象**：Ghostty（Kitty 协议）下表现正常，但切换到 Foot 终端后：Sixel 画面不居中、旋转 90° 后底部进度条与 OSD 向上滚屏刷满全屏、旋转后右侧/下方残留上一帧大图残影，且 Sextant 等字符模式画幅偏长。
- **定位与根因**：
  1. **Sixel 像素尺寸未约束在单元格框内**：Kitty 协议可由终端 GPU 自动缩放到 `c × r` 单元格框内，而 Sixel 按 1:1 物理像素输出。原先代码把 Sixel 宽度下限硬夹在 `640px`，竖屏旋转后算出的高度直接超过终端物理高度，导致 Foot 滚屏并把底部 OSD 顶上去逐帧复制。
  2. **窄区间 `clamp` 截断真实字体几何**：Foot 实测上报 `cell_w = 5px, cell_h = 17px`（真实高宽比 `3.4`），原先 `window_size` 单元格宽度下限 `clamp(6, 48)` 与 `font_aspect.clamp(1.4, 2.4)` 强行截断了真实值，导致字符模式高宽比失真、Sixel 像素框与实际网格错位。
  3. **异步队列旧尺寸残余帧**：旋转/缩放触发 `\x1b[2J` 清屏后，`frame_queue` 中仍有 1~2 帧旧尺寸帧被弹出绘制，随后才切换为新尺寸小图，留下边缘残影。
- **解决**：
  - 启动期读取一次 `window_size()` 并缓存 `cached_cell_px`（仅当 `ioctl` 返回 0 时兜底探测一次 `\x1b[16t`），窗口变化时刷新 `ioctl`，避免热路径重复查询；
  - 放宽 `cell_px`（`2..=64` × `4..=128`）与 `font_aspect`（`0.5..=6.0`）保护边界，Sixel 严格在 `render_cols * cell_w × render_rows * cell_h` 内按 `vid_aspect` 等比计算并向下对齐 6px band；
  - 主循环消费视频帧时跳过尺寸不匹配 `(target_w, target_h)` 的残余帧。

---

## 6. 当前已知工程短板（待改进）

1. **渲染模式与占位清理**：`Sixel` 与 `Sextant (2×3)` 已实现，`Sixel` 支持启动期 DA1 探测并在不支持时自动回退。
2. **错误可诊断性与隐私**：历史记录、收藏夹读写目前在失败时会静默回退且使用手写 JSON 解析；此外网络直链若带临时 Token，历史记录会原样保存完整 URL，后续可增加 `save_network_history` 开关。
3. **测试覆盖面**：目前单元测试主要覆盖滤镜、渲染编码、配置与历史序列化；针对 Seek 边界、EOF、损坏媒体与无音频设备降级的集成测试仍需补充。
4. **代码组织**：原 `src/app.rs` 已按职责拆分为 `src/app/{mod.rs, playback.rs, input.rs, render.rs}`；`src/tui/playlist.rs`（状态与界面渲染同文件）与 `src/tui/settings.rs`（配置与收藏持久化同文件）后续若继续扩展，可再评估是否拆分。
