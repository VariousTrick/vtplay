# vtplay 快捷键与配置文件说明 (KEYBINDINGS & CONFIG)

## 一、 播放界面默认快捷键（全部支持在 `config.toml` 中自定义）

| 按键 | 功能 | 对应配置指令 |
| :--- | :--- | :--- |
| `Space` | 暂停 / 恢复播放 | `pause` |
| `←` / `→` | 快退 5 秒 / 快进 5 秒（内存缓存区间内直接定位关键帧） | `seek -5` / `seek +5` |
| `↑` / `↓` | 快进 60 秒 / 快退 60 秒 | `seek +60` / `seek -60` |
| `+` / `=` / `0` | 音量 +5% | `volume +0.05` |
| `-` / `_` / `9` | 音量 -5% | `volume -0.05` |
| `x` | 静音 / 取消静音 | `mute` |
| `m` | 切换渲染模式（`Kitty` → `Sixel`(若支持) → `Sextant` → `HalfBlock` → `Braille` → `ASCII`） | `cycle-mode` |
| `v` | 切换画面填充模式（`Contain` 适应 → `Cover` 裁剪填满 → `Stretch` 拉伸填满） | `fit` |
| `w` | 开关局部放大与平移模式（`←/→/↑/↓` 或 `hjkl` 平移、`+/-` 缩放、`0/r` 重置、`Esc` 退出） | `zoom` |
| `h` | **切换解码方式**（运行时热重建：`H/W` 硬件加速 ⇄ `S/W` CPU 软解） | `toggle-hwdec` |
| `c` | 切换 3D LUT 色彩风格（`原画` / `高反差黑白` / `自定义拧色` / `~/.config/vtplay/luts/*.cube`） | `cycle-filter` |
| `C` | **打开 / 关闭 LUT 列表选择浮层**（`↑`/`↓` 选片，按 `Enter` 立即应用并懒加载） | `lut-menu` |
| `{` / `}` | 实时旋转自定义留色色相中心（`-10°` / `+10°`，起始中心与幅度可在 `config.toml` 配置 `custom_hue_deg` / `custom_hue_width`） | `hue -10` / `hue +10` |
| `r` | 顺时针旋转画面 90°（`0°` → `90°` → `180°` → `270°`） | `rotate +90` |
| `M` | 水平镜像翻转画面 | `flip-h` |
| `V` | 垂直翻转画面 | `flip-v` |
| `R` | **一键重置默认状态**（1.0x 原速 / 原画滤镜 / 默认方向 / 清除 A-B 循环） | `reset` |
| `?` / `F1` | **打开 / 关闭动态快捷键帮助浮层**（实时反映 `config.toml` 生效键位） | `help` |
| `o` | **显示 / 隐藏左上角诊断面板**（文件/缓存/FPS/分辨率/解码/音频） | `osd` |
| `Tab` | **显示 / 隐藏底部轻量进度控制条**（时间/进度条/模式/音量/滤镜/倍速） | `bottom-bar` |
| `l` | **A-B 片段循环**三态切换（设 A → 设 B 开始循环 → 清除，进度条绿色高亮） | `ab-loop` |
| `g` | **输入时间精确跳转**（支持 `MM:SS` / `HH:MM:SS` / 秒数，`Esc` 取消） | `goto-time` |
| `:` | **打开播放中命令输入窗口**（支持 `Tab` 补全、`↑/↓` 历史及 `:goto` / `:mode` / `:fit` / `:zoom` / `:hwdec` / `:sub` / `:lut` 等命令） | `command` |
| `[` / `]` | **变速不变调**（`0.20x ~ 4.00x`，默认步进 `±0.10x`，近 `1.00x` 自动吸附） | `speed-down` / `speed-up` |
| `s` | **显示 / 隐藏外挂 `.srt` 字幕** | `sub-toggle` |
| `S` | **打开 / 关闭外挂字幕轨道选择浮层**（手动加载同目录 `.srt`） | `sub-menu` |
| `z` / `Z` | **字幕时间轴微调**（默认步进 `±100ms`，可在 `config.toml` 配 `delay_step`） | `sub-delay-earlier` / `sub-delay-later` |
| `Esc` | 分层关闭当前浮层（播放列表 → 帮助浮层 → 状态栏 → 提示，防误退） | `close` |
| `q` | 退出播放 | `quit` |

---

## 二、 右侧分屏播放列表（按 `p` 开关，不抢占视频方向键）

| 按键 | 功能 | 对应配置指令 |
| :--- | :--- | :--- |
| `p` | 打开 / 关闭右侧分屏播放列表（左侧画面自动等比缩小居中） | `playlist` |
| `Shift + ↑` / `Shift + ↓`（或 `k` / `j`） | 在播放列表里上下移动选片光标 | `playlist-up` / `playlist-down` |
| `Shift + ←` / `Shift + →`（或 `1` / `2` / `3`） | 切换顶部分区 Tab（`1.列表` / `2.历史` / `3.收藏`） | `playlist-tab-prev` / `playlist-tab-next` |
| `Enter` | 立即无缝切换播放光标选中的视频 | `playlist-play` |
| `<` / `>`（或 `,` / `.`） | 直接盲切上一集 / 下一集 | `prev` / `next` |
| `f` | 收藏 / 取消收藏当前（或光标选中）的视频 | `favorite` |
| `a` | 开启 / 关闭「自动连播下一集」（持久化保存） | `auto-next` |
| `Delete` / `Backspace` | 从「当前列表」或「收藏夹」移除选中条目 | `playlist-remove` |

---

## 三、 配置文件说明 (`~/.config/vtplay/config.toml`)

可直接在启动器主菜单进入 **设置**（分为 **[1] 播放器设置** 与 **[2] 按键配置** 两个独立分类，支持 `Tab` / `1` / `2` 切换）调整常用项并保存，或执行 `vtplay --dump-config > ~/.config/vtplay/config.toml` 导出默认配置模板。程序已内置全部默认值，只需保留或取消注释你想修改的项即可；将 `.cube` 3D LUT 调色文件放入 `~/.config/vtplay/luts/` 目录后，播放中按 `c` / `C` 键即可按需懒加载并切换（或通过 `--lut <FILE>` 指定；若播放 **HDR 视频画面发灰**，可从 [HDR-to-SDR-LUTs_YouTube](https://github.com/Animesh-Does-Code/HDR-to-SDR-LUTs_YouTube) 放入如 `1000nits_HDR-to-SDR.cube` 即可直接校色，播普通 SDR 时再切回「原画」）：

```toml
[general]
loop_mode = "sequential"       # stop / sequential / playlist / single
auto_next = true
auto_scan_dir = true
default_render_mode = "auto"   # auto / kitty / sixel / sextant / half-block / braille / ascii
hwdec = "auto"                 # auto / vaapi / cuda / vulkan / no
cache_mb = 128                 # 网络流前向缓冲上限 (16 ~ 2048 MB，本地文件自动精简为 24MB)
back_cache_mb = 64             # 视频回看缓存上限 (8 ~ 512 MB，本地文件自动限制在 32MB 内)
default_volume = 1.00
speed_step = 0.10              # [ / ] 默认每次增减步进 (0.05 ~ 1.00)
custom_hue_deg = 355.0         # 自定义拧色初始色相中心 (0.0 ~ 360.0 度)
custom_hue_width = 24.0        # 自定义拧色保留色相半宽幅度 (5.0 ~ 90.0 度)
default_lut = ""               # 默认启动加载的外部 .cube 文件名或路径（留空则按原画启动）
default_rotation = 0           # 默认画面顺时针旋转角度 (0 / 90 / 180 / 270)
default_flip_h = false         # 默认是否水平镜像
default_flip_v = false         # 默认是否垂直翻转
reset_transform_on_next = true # 切集时是否自动重置方向为默认（false 则跨集保持）
max_fps = 0                    # 渲染最大帧率上限 (0 不限制，10 ~ 120 可为低配/SSH 降耗)
language = "auto"              # 界面语言: auto / zh-cn / en

[osd]
font = ""                      # 自定义字体路径或字体名（留空走系统默认，例: "/path/to/font.ttf"）
font_size = 28.0               # Kitty 模式下气泡像素字号 (14.0 ~ 64.0)
position = "top-left"          # 气泡位置: "top-left" / "top-right"
bar = true                     # 快进时是否同步显示底部进度条 (false 时快进不弹底栏)
seek_percent = true            # 跳转气泡是否同时显示百分比 (如 00:12 / 05:00 (4%))

[subtitle]
font = ""                      # 外挂字幕字体路径或字体名（仅 Kitty 模式生效，留空懒加载系统默认字体）
font_size = 34.0               # Kitty 模式下字幕像素字号 (16.0 ~ 72.0)
enabled = true                 # 是否在打开视频时自动加载同目录匹配的 .srt 字幕
delay_step = 0.10              # z / Z 调整字幕延迟的默认步进（秒，0.10 即 100ms）

[colors]
toast = "#e6ebf5"              # 气泡文字默认白色
progress = "#89dceb"           # 进度条高亮色
pause = "#f9e2af"              # 暂停文字与进度条色
ab_loop = "#a6e3a1"            # A-B 循环高亮色
speed = "#89dceb"              # 倍速徽标色
volume = "#fab387"             # 音量文字色
filter = "#fab387"             # 滤镜标签色
text = "#e6ebf5"               # 主文本色

[keys]
# 支持参数化指令，未列出的键位保持内置默认；若同一键在 [keys] 中重复定义，设置页底部会提示冲突警告：
# 常用键名: space / enter / esc / tab / backspace / delete / up / down / left / right / f1..f12 / a..z / A..Z / shift+up / ctrl+c
"right" = "seek +5"
"left" = "seek -5"
"up" = "seek +60"
"down" = "seek -60"
# 自由自定义示例：
# "d" = "seek +3"              # 每次快进 3 秒
# "g" = "speed +0.25"          # 每次加速 0.25x
# "2" = "speed =2.0"           # 一键直达 2.0x 倍速
# "l" = "ab-loop"
# "R" = "reset"
```

### 全部配置字段参考表

| 段落 / 字段 | 取值 / 类型 | 默认值 | 说明 |
| :--- | :--- | :--- | :--- |
| `[general].loop_mode` | `stop` / `sequential` / `playlist` / `single` | `sequential` | 播完停止 / 顺序连播 / 列表循环 / 单曲循环 |
| `[general].auto_next` | `true` / `false` | `true` | 兼容旧字段，与 `loop_mode` 联动 |
| `[general].auto_scan_dir` | `true` / `false` | `true` | 单播本地视频时自动扫描同目录视频加入播放列表 |
| `[general].default_render_mode` | `auto` / `kitty` / `sixel` / `sextant` / `half-block` / `braille` / `ascii` | `auto` | 默认渲染后端 |
| `[general].hwdec` | `auto` / `vaapi` / `cuda` / `vulkan` / `no` | `auto` | 硬件解码偏好（不可用时自动回退软解） |
| `[general].cache_mb` | `16` ~ `2048` (`usize`) | `128` | 网络流前向缓存上限（MB）；本地文件自动精简为 24MB |
| `[general].back_cache_mb` | `8` ~ `512` (`usize`) | `64` | 视频回看缓存上限（MB）；本地文件自动限制在 32MB 内 |
| `[general].default_volume` | `0.1` ~ `2.0` (`f32`) | `1.00` | 默认启动音量 |
| `[general].speed_step` | `0.05` ~ `1.00` (`f32`) | `0.10` | `[` / `]` 每次倍速增减步进 |
| `[general].custom_hue_deg` | `0.0` ~ `360.0` (`f32`) | `355.0` | 自定义拧色滤镜初始色相中心（度） |
| `[general].custom_hue_width` | `5.0` ~ `90.0` (`f32`) | `24.0` | 自定义拧色滤镜保留色相半宽（度） |
| `[general].default_lut` | 字符串 | `""` | 默认启动加载的外部 `.cube` 文件名（位于 `~/.config/vtplay/luts/`）或路径 |
| `[general].default_rotation` | `0` / `90` / `180` / `270` | `0` | 默认顺时针旋转角度 |
| `[general].default_flip_h` | `true` / `false` | `false` | 默认开启水平镜像 |
| `[general].default_flip_v` | `true` / `false` | `false` | 默认开启垂直翻转 |
| `[general].reset_transform_on_next` | `true` / `false` | `true` | 切集时是否重置画面方向为默认（`false` 则跨集保持） |
| `[general].max_fps` | `0` 或 `10` ~ `120` | `0` | 渲染输出最大帧率上限（`0` 不限制；低配/SSH 可设 `24` 或 `30`） |
| `[general].language` | `auto` / `zh-cn` / `en` | `auto` | 界面语言 |
| `[osd].font` | 字符串 | `""` | OSD 像素字体路径或字体名（仅 Kitty 模式生效，留空走系统默认） |
| `[osd].font_size` | `14.0` ~ `64.0` (`f32`) | `28.0` | Kitty 模式下 OSD 像素字号 |
| `[osd].position` | `top-left` / `top-right` | `top-left` | OSD 气泡位置 |
| `[osd].bar` | `true` / `false` | `true` | 快进/快退时是否同步显示底部进度条 |
| `[osd].seek_percent` | `true` / `false` | `true` | 跳转气泡是否同时显示百分比 |
| `[subtitle].font` | 字符串 | `""` | 外挂字幕像素字体路径或字体名（仅 Kitty 模式生效） |
| `[subtitle].font_size` | `16.0` ~ `72.0` (`f32`) | `34.0` | Kitty 模式下外挂字幕像素字号 |
| `[subtitle].enabled` | `true` / `false` | `true` | 打开本地视频时是否自动加载同目录匹配 `.srt` 字幕 |
| `[subtitle].delay_step` | `0.05` ~ `2.00` (`f32`) | `0.10` | `z` / `Z` 调整字幕延迟默认步进（秒） |
| `[colors].*` | `#RRGGBB` | 见上方示例 | `toast` / `progress` / `pause` / `ab_loop` / `speed` / `volume` / `filter` / `text` 配色 |

### 全部可配置指令参考表 (`[keys]`)

| 指令语法 | 说明 | 示例 |
| :--- | :--- | :--- |
| `seek <秒>` | 相对当前位置跳转指定秒数（正快进 / 负快退） | `"right" = "seek +5"` / `"d" = "seek +3"` |
| `speed <+增量/-减量>` | 相对调整倍速（范围 `0.20x ~ 4.00x`） | `"]" = "speed +0.1"` / `"[" = "speed -0.1"` |
| `speed =<倍速>` | 直接设定为目标倍速（范围 `0.20x ~ 4.00x`） | `"2" = "speed =2.0"` |
| `speed-up` / `speed-down` / `speed-reset` | 按 `speed_step` 增减或重置为 `1.00x` | `"]" = "speed-up"` |
| `volume <+增量/-减量>` | 调节音量（小数或百分比） | `"+" = "volume +0.05"` / `"+" = "volume +5%"` |
| `hue <+度/-度>` | 旋转自定义留色色相中心 | `"{" = "hue -10"` / `"}" = "hue +10"` |
| `rotate <+度/-度/0>` | 旋转画面指定角度（`0` 重置为 `0°`） | `"r" = "rotate +90"` / `"0" = "rotate 0"` |
| `flip-h` / `flip-v` | 水平镜像 / 垂直翻转画面 | `"M" = "flip-h"` / `"V" = "flip-v"` |
| `pause` / `mute` / `quit` | 暂停、静音、退出 | `"space" = "pause"` |
| `ab-loop` / `goto-time` / `reset` / `help` / `osd` / `bottom-bar` / `close` | A-B 循环、时间输入跳转、重置、帮助、诊断面板、底栏、分层关闭 | `"l" = "ab-loop"` / `"g" = "goto-time"` |
| `cycle-mode` / `toggle-hwdec` / `cycle-filter` / `lut-menu` | 切换渲染后端 / 运行时切换硬软解 / 轮切色彩滤镜 / 打开 LUT 列表 | `"m" = "cycle-mode"` / `"C" = "lut-menu"` |
| `sub-toggle` / `sub-menu` / `sub-delay` / `sub-delay-earlier` / `sub-delay-later` | 开关字幕 / 字幕轨道菜单 / 显式或按步进调整字幕延迟 | `"s" = "sub-toggle"` / `"z" = "sub-delay -0.10"` |
| `playlist` / `playlist-up` / `playlist-down` | 播放列表开关与光标移动 | `"p" = "playlist"` |
| `playlist-tab-prev` / `playlist-tab-next` / `playlist-tab <1-3>` | 播放列表 Tab 切换 | `"shift+right" = "playlist-tab-next"` |
| `playlist-play` / `playlist-remove` / `favorite` / `auto-next` | 播放选中、移除、收藏、切四态连播 | `"enter" = "playlist-play"` |
| `next` / `prev` / `none` | 下一集、上一集、解绑默认按键 | `"none"` 可屏蔽默认快捷键 |

---

## 四、 启动器菜单与本地文件浏览器

### 主菜单
| 按键 | 功能 |
| :--- | :--- |
| `↑` / `↓`（或 `k` / `j`） | 上下选择菜单项 |
| `1` ~ `5` / `Enter` | 进入对应子界面（含设置菜单）或退出 |
| `a` | 切换「自动连播下一集」持久化开关 |
| `s` | 切换「单播时自动扫描同目录加入列表」持久化开关 |
| `q` / `Esc` | 退出程序 |

### 本地媒体浏览器
| 按键 | 功能 |
| :--- | :--- |
| `↑` / `↓`（或 `k` / `j`） | 上下移动文件光标 |
| `Space` / `+` | 将选中文件加入（或取消）右侧「待播队列」 |
| `-` / `d` / `Delete` | 将选中文件移出待播队列（若光标不在队列项上则移除队尾） |
| `a` | 一键将当前目录下的所有视频按顺序加入待播队列 |
| `c` | 清空待播队列 |
| `Enter` / `p` | 若有已选队列则按勾选顺序开播；否则进入目录或播放当前文件 |
| `Backspace` / `←` | 返回上级目录 |
| `Esc` | 返回主菜单 |
