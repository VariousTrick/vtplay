// 实时 3D LUT（三线性插值）色彩风格滤镜引擎
// 在切换风格时预计算 33x33x33（或加载外部 .cube 3D LUT）查找表，逐帧仅执行定点整数三线性插值，零色彩断层、零浮点开销
use std::path::{Path, PathBuf};

use clap::ValueEnum;
use log::{debug, warn};

const LUT_N: usize = 33;
const LUT_MAX_IDX: usize = LUT_N - 1; // 32

/// 外部加载的 .cube 3D LUT 查找表（已重排为内部 B 轴最快索引顺序）
#[derive(Debug, Clone)]
pub struct ExternalCubeLut {
    pub name: String,
    pub size: usize,
    pub lut: Vec<[u8; 3]>,
}

/// 延迟加载的外部 .cube LUT 目录索引条目（启动仅记录路径，切到时再按需解析）
#[derive(Debug, Clone)]
pub struct ExternalLutEntry {
    pub name: String,
    pub path: PathBuf,
    pub cached: Option<ExternalCubeLut>,
}

/// 支持的实时画面色彩风格预设（其余风格通过 ~/.config/vtplay/luts/*.cube 扩展）
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Default)]
pub enum ColorFilterPreset {
    /// 原画直出（零处理开销）
    #[default]
    Original,
    /// 黑色电影 · 高反差黑白（经典 Noir S 曲线）
    NoirBw,
    /// 自定义留色 · 色相旋钮（可用 { / } 实时旋转保留的色相中心）
    CustomHue,
}

impl ColorFilterPreset {
    /// 循环切换下一预设风格
    pub fn next(self) -> Self {
        match self {
            Self::Original => Self::NoirBw,
            Self::NoirBw => Self::CustomHue,
            Self::CustomHue => Self::Original,
        }
    }

    /// 获取用于 OSD 浮层展示的本地化名称
    pub fn display_name(self, lang: crate::i18n::Lang) -> &'static str {
        let i18n = crate::i18n::I18n(lang);
        match self {
            Self::Original => i18n.tr("osd.filter_original"),
            Self::NoirBw => i18n.tr("osd.filter_noir"),
            Self::CustomHue => i18n.tr("osd.filter_custom_hue"),
        }
    }
}

/// 实时 3D LUT 色彩滤镜处理器
pub struct ColorFilter {
    preset: ColorFilterPreset,
    lang: crate::i18n::Lang,
    custom_hue_deg: f32,
    custom_hue_width: f32,
    lut_size: usize,
    lut: Vec<[u8; 3]>,
    external_luts: Vec<ExternalLutEntry>,
    active_external: Option<usize>,
}

impl ColorFilter {
    #[allow(dead_code)]
    pub fn new(preset: ColorFilterPreset) -> Self {
        Self::with_hue_config(preset, 355.0, 24.0)
    }

    /// 使用用户自定义的初始拧色中心位置（度）与保留幅度半宽（度）创建滤镜处理器
    pub fn with_hue_config(
        preset: ColorFilterPreset,
        custom_hue_deg: f32,
        custom_hue_width: f32,
    ) -> Self {
        let external_luts = crate::tui::settings::config_dir()
            .map(|d| discover_luts_in_dir(&d.join("luts")))
            .unwrap_or_default();

        let mut filter = Self {
            preset,
            lang: crate::i18n::Lang::ZhCn,
            custom_hue_deg: custom_hue_deg.rem_euclid(360.0),
            custom_hue_width: custom_hue_width.clamp(5.0, 90.0),
            lut_size: LUT_N,
            lut: Vec::new(),
            external_luts,
            active_external: None,
        };
        filter.rebuild_lut();
        filter
    }

    #[allow(dead_code)]
    pub fn preset(&self) -> ColorFilterPreset {
        self.preset
    }

    pub fn custom_hue_deg(&self) -> u16 {
        self.custom_hue_deg.round() as u16 % 360
    }

    pub fn set_lang(&mut self, lang: crate::i18n::Lang) {
        self.lang = lang;
    }

    /// 返回当前生效的滤镜名称（内置预设或外部 .cube LUT），原画时返回 None
    pub fn active_label(&self) -> Option<String> {
        if let Some(idx) = self.active_external {
            return self
                .external_luts
                .get(idx)
                .map(|l| format!("LUT · {}", l.name));
        }
        if self.preset == ColorFilterPreset::Original {
            None
        } else {
            Some(self.preset.display_name(self.lang).to_string())
        }
    }

    /// 从指定路径加载并立即激活一个 .cube 3D LUT 文件
    pub fn load_external_file(&mut self, path: &Path) -> Result<String, String> {
        let ext = load_cube_file(path)?;
        let label = format!("LUT · {}", ext.name);
        if let Some(pos) = self.external_luts.iter().position(|l| l.name == ext.name) {
            self.external_luts[pos].path = path.to_path_buf();
            self.external_luts[pos].cached = Some(ext);
            let _ = self.activate_external(pos);
        } else {
            self.external_luts.push(ExternalLutEntry {
                name: ext.name.clone(),
                path: path.to_path_buf(),
                cached: Some(ext),
            });
            let pos = self.external_luts.len() - 1;
            let _ = self.activate_external(pos);
        }
        Ok(label)
    }

    fn activate_external(&mut self, idx: usize) -> Result<(), String> {
        let entry = self
            .external_luts
            .get_mut(idx)
            .ok_or_else(|| "LUT 索引越界".to_string())?;
        if entry.cached.is_none() {
            let loaded = load_cube_file(&entry.path)?;
            debug!("按需懒加载外部 3D LUT: {} ({}³)", loaded.name, loaded.size);
            entry.cached = Some(loaded);
        }
        if let Some(ref ext) = entry.cached {
            self.active_external = Some(idx);
            self.lut_size = ext.size;
            self.lut = ext.lut.clone();
        }
        Ok(())
    }

    fn try_activate_next_external(
        &mut self,
        start_idx: usize,
    ) -> Option<(String, Option<u16>, bool)> {
        while start_idx < self.external_luts.len() {
            match self.activate_external(start_idx) {
                Ok(()) => {
                    let label = self.active_label().unwrap_or_default();
                    return Some((label, None, false));
                }
                Err(err) => {
                    let bad_path = self.external_luts[start_idx].path.display().to_string();
                    warn!("跳过无效 .cube 文件 {}: {}", bad_path, err);
                    self.external_luts.remove(start_idx);
                }
            }
        }
        None
    }

    /// 返回所有可选滤镜列表（内置预设 + 外部 .cube 索引）及当前激活项索引
    pub fn list_items(&self) -> (Vec<String>, usize) {
        let mut items = vec![
            ColorFilterPreset::Original.display_name(self.lang).to_string(),
            ColorFilterPreset::NoirBw.display_name(self.lang).to_string(),
            ColorFilterPreset::CustomHue.display_name(self.lang).to_string(),
        ];
        for ext in &self.external_luts {
            items.push(format!("LUT · {}", ext.name));
        }
        let active_idx = if let Some(ext_idx) = self.active_external {
            3 + ext_idx
        } else {
            match self.preset {
                ColorFilterPreset::Original => 0,
                ColorFilterPreset::NoirBw => 1,
                ColorFilterPreset::CustomHue => 2,
            }
        };
        (items, active_idx)
    }

    /// 按列表索引直接激活内置预设或按需懒加载外部 .cube LUT
    pub fn select_index(&mut self, idx: usize) -> Result<(String, Option<u16>, bool), String> {
        match idx {
            0 => {
                self.active_external = None;
                self.preset = ColorFilterPreset::Original;
                self.rebuild_lut();
                Ok((
                    ColorFilterPreset::Original.display_name(self.lang).to_string(),
                    None,
                    true,
                ))
            }
            1 => {
                self.active_external = None;
                self.preset = ColorFilterPreset::NoirBw;
                self.rebuild_lut();
                Ok((
                    ColorFilterPreset::NoirBw.display_name(self.lang).to_string(),
                    None,
                    false,
                ))
            }
            2 => {
                self.active_external = None;
                self.preset = ColorFilterPreset::CustomHue;
                self.rebuild_lut();
                Ok((
                    ColorFilterPreset::CustomHue.display_name(self.lang).to_string(),
                    Some(self.custom_hue_deg()),
                    false,
                ))
            }
            n => {
                let ext_idx = n - 3;
                self.activate_external(ext_idx)?;
                let label = self.active_label().unwrap_or_default();
                Ok((label, None, false))
            }
        }
    }

    /// 循环切换内置预设与 ~/.config/vtplay/luts/ 下的外部 .cube LUT（按需懒加载）
    /// 返回: (显示名称, 可选自定义色相角度, 是否为原画)
    pub fn cycle_preset(&mut self) -> (String, Option<u16>, bool) {
        if let Some(idx) = self.active_external {
            if let Some(res) = self.try_activate_next_external(idx + 1) {
                return res;
            }
            self.active_external = None;
            self.preset = ColorFilterPreset::Original;
            self.rebuild_lut();
            return (
                ColorFilterPreset::Original.display_name(self.lang).to_string(),
                None,
                true,
            );
        }

        if self.preset == ColorFilterPreset::CustomHue && !self.external_luts.is_empty() {
            if let Some(res) = self.try_activate_next_external(0) {
                return res;
            }
        }

        self.preset = self.preset.next();
        self.rebuild_lut();
        let hue = if self.preset == ColorFilterPreset::CustomHue {
            Some(self.custom_hue_deg())
        } else {
            None
        };
        (
            self.preset.display_name(self.lang).to_string(),
            hue,
            self.preset == ColorFilterPreset::Original,
        )
    }

    /// 实时旋转自定义保留色相中心（度），若当前不在 CustomHue 模式则自动切换过去
    pub fn adjust_hue(&mut self, delta_deg: f32) -> (String, u16) {
        self.active_external = None;
        self.preset = ColorFilterPreset::CustomHue;
        self.custom_hue_deg = (self.custom_hue_deg + delta_deg).rem_euclid(360.0);
        self.rebuild_lut();
        (
            self.preset.display_name(self.lang).to_string(),
            self.custom_hue_deg(),
        )
    }

    /// 重置回原画风格
    pub fn reset(&mut self) {
        self.active_external = None;
        self.preset = ColorFilterPreset::Original;
        self.rebuild_lut();
    }

    /// 对 RGB24 帧缓冲执行原地定点整数四面体插值映射（大帧自动多线程分块，零堆内存分配）
    pub fn apply_in_place(&self, rgb_data: &mut [u8]) {
        if self.active_external.is_none() && self.preset == ColorFilterPreset::Original {
            return;
        }
        let lut_n = self.lut_size;
        if lut_n < 2 || self.lut.len() != lut_n * lut_n * lut_n {
            return;
        }

        let pixel_count = rgb_data.len() / 3;
        let threads = if pixel_count >= 480_000 {
            std::thread::available_parallelism()
                .map(|n| n.get().min(6))
                .unwrap_or(1)
        } else {
            1
        };

        if threads <= 1 {
            apply_lut_tetrahedral_slice(&self.lut, lut_n, rgb_data);
            return;
        }

        let chunk_bytes = pixel_count.div_ceil(threads).max(1) * 3;
        std::thread::scope(|s| {
            for chunk in rgb_data.chunks_mut(chunk_bytes) {
                s.spawn(move || apply_lut_tetrahedral_slice(&self.lut, lut_n, chunk));
            }
        });
    }

    /// 预计算 33x33x33 三维色彩查找表
    fn rebuild_lut(&mut self) {
        self.lut_size = LUT_N;
        if self.preset == ColorFilterPreset::Original {
            self.lut.clear();
            return;
        }

        let mut table = Vec::with_capacity(LUT_N * LUT_N * LUT_N);
        let inv = 1.0 / (LUT_MAX_IDX as f32);

        for ri in 0..LUT_N {
            let r = (ri as f32) * inv;
            for gi in 0..LUT_N {
                let g = (gi as f32) * inv;
                for bi in 0..LUT_N {
                    let b = (bi as f32) * inv;
                    let (or, og, ob) = self.eval_pixel(r, g, b);
                    table.push([
                        (or.clamp(0.0, 1.0) * 255.0).round() as u8,
                        (og.clamp(0.0, 1.0) * 255.0).round() as u8,
                        (ob.clamp(0.0, 1.0) * 255.0).round() as u8,
                    ]);
                }
            }
        }
        self.lut = table;
    }

    #[inline]
    fn eval_pixel(&self, r: f32, g: f32, b: f32) -> (f32, f32, f32) {
        match self.preset {
            ColorFilterPreset::Original => (r, g, b),
            ColorFilterPreset::NoirBw => {
                let luma = perceptual_luma(r, g, b);
                let noir = noir_s_curve(luma, 1.32) * 0.96;
                (noir, noir, noir)
            }
            ColorFilterPreset::CustomHue => eval_selective_hue(
                r,
                g,
                b,
                self.custom_hue_deg,
                self.custom_hue_width,
                0.28,
                1.30,
                0.08,
            ),
        }
    }
}

#[inline]
fn perceptual_luma(r: f32, g: f32, b: f32) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// 电影 Noir 柔和 S 型对比度曲线（压深暗部、保留高光通透度，不死黑不刺眼）
#[inline]
fn noir_s_curve(luma: f32, strength: f32) -> f32 {
    let centered = luma - 0.5;
    let s = (luma * luma * (3.0 - 2.0 * luma)) - luma;
    (0.5 + centered + s * (strength - 1.0)).clamp(0.0, 1.0)
}

#[inline]
fn rgb_to_hsv(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;

    let h = if delta < 1e-5 {
        0.0
    } else if (max - r).abs() < 1e-5 {
        60.0 * (((g - b) / delta).rem_euclid(6.0))
    } else if (max - g).abs() < 1e-5 {
        60.0 * (((b - r) / delta) + 2.0)
    } else {
        60.0 * (((r - g) / delta) + 4.0)
    };

    let s = if max < 1e-5 { 0.0 } else { delta / max };
    (h, s, max)
}

#[inline]
fn hue_distance(h1: f32, h2: f32) -> f32 {
    let d = (h1 - h2).abs();
    d.min(360.0 - d)
}

/// 按色相与饱和度平滑羽化留色（边缘丝滑不割裂，背景呈低饱和暗调）
#[inline]
fn eval_selective_hue(
    r: f32,
    g: f32,
    b: f32,
    target_hue: f32,
    hue_half_width: f32,
    min_sat: f32,
    sat_boost: f32,
    bg_chroma_keep: f32,
) -> (f32, f32, f32) {
    let (h, s, _v) = rgb_to_hsv(r, g, b);
    let luma = perceptual_luma(r, g, b);

    // 宽范围 smoothstep 计算色相权重与饱和度权重，彻底杜绝生硬抠图边缘
    let h_dist = hue_distance(h, target_hue);
    let w_hue = 1.0 - smoothstep(hue_half_width * 0.45, hue_half_width * 1.15, h_dist);
    let w_sat = smoothstep(min_sat * 0.65, min_sat * 1.45, s);
    let w = (w_hue * w_sat).clamp(0.0, 1.0);

    // 低调背景：高反差 S 曲线压暗至 0.66x，保留极微弱空气感底色
    let bg_luma = noir_s_curve(luma, 1.26) * 0.66;
    let bg_r = lerp(bg_luma, r * 0.66, bg_chroma_keep);
    let bg_g = lerp(bg_luma, g * 0.66, bg_chroma_keep);
    let bg_b = lerp(bg_luma, b * 0.66, bg_chroma_keep);

    // 高亮前景：适度提纯饱和度，保持自然立体光影
    let fg_r = lerp(luma, r, sat_boost) * 1.04;
    let fg_g = lerp(luma, g, sat_boost) * 1.04;
    let fg_b = lerp(luma, b, sat_boost) * 1.04;

    (
        lerp(bg_r, fg_r, w),
        lerp(bg_g, fg_g, w),
        lerp(bg_b, fg_b, w),
    )
}

fn parse_vec3(rest: &str) -> Result<[f32; 3], String> {
    let mut parts = rest.split_whitespace();
    let (Some(a), Some(b), Some(c)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(format!("无效的三元向量: {}", rest.trim()));
    };
    Ok([
        a.parse::<f32>()
            .map_err(|_| format!("无效浮点数 '{}'", a))?,
        b.parse::<f32>()
            .map_err(|_| format!("无效浮点数 '{}'", b))?,
        c.parse::<f32>()
            .map_err(|_| format!("无效浮点数 '{}'", c))?,
    ])
}

/// 解析标准 Adobe/Iridas .cube 3D LUT 文本并重排为内部 B 轴最快索引顺序
pub fn parse_cube_lut(content: &str, fallback_name: &str) -> Result<ExternalCubeLut, String> {
    let mut size: Option<usize> = None;
    let mut domain_min = [0.0f32; 3];
    let mut domain_max = [1.0f32; 3];
    let mut raw_points: Vec<[u8; 3]> = Vec::new();

    for raw_line in content.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }

        if line.starts_with("TITLE") {
            continue;
        }
        if line.starts_with("LUT_1D_SIZE") {
            return Err("暂不支持 1D .cube LUT，仅支持 3D LUT".to_string());
        }
        if let Some(rest) = line.strip_prefix("LUT_3D_SIZE") {
            let n: usize = rest
                .trim()
                .parse()
                .map_err(|_| format!("无效的 LUT_3D_SIZE: {}", rest.trim()))?;
            if !(2..=128).contains(&n) {
                return Err(format!("LUT_3D_SIZE 超出支持范围 (2..=128): {}", n));
            }
            size = Some(n);
            raw_points.reserve(n * n * n);
            continue;
        }
        if let Some(rest) = line.strip_prefix("DOMAIN_MIN") {
            domain_min = parse_vec3(rest)?;
            continue;
        }
        if let Some(rest) = line.strip_prefix("DOMAIN_MAX") {
            domain_max = parse_vec3(rest)?;
            continue;
        }
        if line.starts_with("LUT_1D_INPUT_RANGE") || line.starts_with("LUT_3D_INPUT_RANGE") {
            continue;
        }

        let mut parts = line.split_whitespace();
        let (Some(rs), Some(gs), Some(bs)) = (parts.next(), parts.next(), parts.next()) else {
            return Err(format!("无法解析 LUT 数据行: {}", line));
        };
        if parts.next().is_some() {
            return Err(format!("LUT 数据行列数过多: {}", line));
        }
        let r: f32 = rs.parse().map_err(|_| format!("无效浮点数 '{}'", rs))?;
        let g: f32 = gs.parse().map_err(|_| format!("无效浮点数 '{}'", gs))?;
        let b: f32 = bs.parse().map_err(|_| format!("无效浮点数 '{}'", bs))?;

        raw_points.push([
            (r.clamp(0.0, 1.0) * 255.0).round() as u8,
            (g.clamp(0.0, 1.0) * 255.0).round() as u8,
            (b.clamp(0.0, 1.0) * 255.0).round() as u8,
        ]);
    }

    let n = size.ok_or_else(|| "缺少 LUT_3D_SIZE 声明".to_string())?;
    let expected = n * n * n;
    if raw_points.len() != expected {
        return Err(format!(
            ".cube 数据点数不匹配: 期望 {} ({}³), 实际 {}",
            expected,
            n,
            raw_points.len()
        ));
    }

    // .cube 标准顺序为 R 最快、G 次之、B 最慢 (idx = b*N^2 + g*N + r)
    // 内部三线性插值器使用 B 最快、G 次之、R 最慢 (idx = r*N^2 + g*N + b)
    let mut lut = vec![[0u8; 3]; expected];
    let default_domain = domain_min == [0.0, 0.0, 0.0] && domain_max == [1.0, 1.0, 1.0];
    if default_domain {
        for b in 0..n {
            for g in 0..n {
                for r in 0..n {
                    let src = b * n * n + g * n + r;
                    let dst = r * n * n + g * n + b;
                    lut[dst] = raw_points[src];
                }
            }
        }
    } else {
        // 若存在非 [0, 1] 输入域，按 DOMAIN_MIN/MAX 重采样映射到 [0, 1] 规范网格，保证逐帧查表零额外开销
        let max_idx = (n - 1) as f32;
        let sample_axis = |v: f32, ch: usize| -> (usize, usize, f32) {
            let span = (domain_max[ch] - domain_min[ch]).max(1e-6);
            let norm = ((v - domain_min[ch]) / span).clamp(0.0, 1.0) * max_idx;
            let i0 = (norm.floor() as usize).min(n - 2);
            (i0, i0 + 1, norm - i0 as f32)
        };
        for r in 0..n {
            let (r0, r1, fr) = sample_axis(r as f32 / max_idx, 0);
            for g in 0..n {
                let (g0, g1, fg) = sample_axis(g as f32 / max_idx, 1);
                for b in 0..n {
                    let (b0, b1, fb) = sample_axis(b as f32 / max_idx, 2);
                    let idx = |ri: usize, gi: usize, bi: usize| bi * n * n + gi * n + ri;
                    let c000 = raw_points[idx(r0, g0, b0)];
                    let c001 = raw_points[idx(r0, g0, b1)];
                    let c010 = raw_points[idx(r0, g1, b0)];
                    let c011 = raw_points[idx(r0, g1, b1)];
                    let c100 = raw_points[idx(r1, g0, b0)];
                    let c101 = raw_points[idx(r1, g0, b1)];
                    let c110 = raw_points[idx(r1, g1, b0)];
                    let c111 = raw_points[idx(r1, g1, b1)];
                    let mut out = [0u8; 3];
                    for ch in 0..3 {
                        let c00 = lerp(c000[ch] as f32, c001[ch] as f32, fb);
                        let c01 = lerp(c010[ch] as f32, c011[ch] as f32, fb);
                        let c10 = lerp(c100[ch] as f32, c101[ch] as f32, fb);
                        let c11 = lerp(c110[ch] as f32, c111[ch] as f32, fb);
                        let c0 = lerp(c00, c01, fg);
                        let c1 = lerp(c10, c11, fg);
                        out[ch] = lerp(c0, c1, fr).round().clamp(0.0, 255.0) as u8;
                    }
                    lut[r * n * n + g * n + b] = out;
                }
            }
        }
    }

    Ok(ExternalCubeLut {
        name: fallback_name.to_string(),
        size: n,
        lut,
    })
}

/// 从磁盘加载单个 .cube 文件
pub fn load_cube_file(path: &Path) -> Result<ExternalCubeLut, String> {
    let content = std::fs::read_to_string(path)
        .map_err(|e| format!("读取 .cube 文件失败 ({}): {}", path.display(), e))?;
    let fallback_name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Custom LUT");
    parse_cube_lut(&content, fallback_name)
}

/// 扫描指定目录下所有 .cube 文件路径（仅建索引不读内容，按文件名排序）
pub fn discover_luts_in_dir(dir: &Path) -> Vec<ExternalLutEntry> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<_> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("cube"))
        })
        .collect();
    paths.sort();

    paths
        .into_iter()
        .map(|path| {
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Custom LUT")
                .to_string();
            ExternalLutEntry {
                name,
                path,
                cached: None,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_original_is_noop() {
        let filter = ColorFilter::new(ColorFilterPreset::Original);
        let mut data = vec![123, 45, 210, 0, 255, 128];
        let orig = data.clone();
        filter.apply_in_place(&mut data);
        assert_eq!(data, orig);
    }

    #[test]
    fn test_noir_bw_desaturates_colors() {
        let filter = ColorFilter::new(ColorFilterPreset::NoirBw);
        let mut data = vec![220, 30, 40, 20, 200, 30];
        filter.apply_in_place(&mut data);
        assert_eq!(data[0], data[1]);
        assert_eq!(data[1], data[2]);
        assert_eq!(data[3], data[4]);
        assert_eq!(data[4], data[5]);
    }

    #[test]
    fn test_custom_hue_respects_configurable_center_and_width() {
        // 默认 355° 留红去绿
        let filter = ColorFilter::with_hue_config(ColorFilterPreset::CustomHue, 355.0, 20.0);
        let mut data = vec![220, 20, 35, 20, 200, 30];
        filter.apply_in_place(&mut data);
        assert!(
            data[0] > data[1] + 100,
            "red pixel lost red: {:?}",
            &data[0..3]
        );
        let green_chroma = (data[4] as i32 - data[3] as i32).abs();
        assert!(
            green_chroma < 30,
            "green pixel was not desaturated: {:?}",
            &data[3..6]
        );

        // 设为 215°（蓝）且宽度 25° 时，蓝色保留而红色去色
        let blue_filter = ColorFilter::with_hue_config(ColorFilterPreset::CustomHue, 215.0, 25.0);
        let mut blue_data = vec![25, 110, 230, 220, 20, 35];
        blue_filter.apply_in_place(&mut blue_data);
        assert!(
            blue_data[2] > blue_data[0] + 100,
            "blue pixel lost blue: {:?}",
            &blue_data[0..3]
        );
        let red_chroma = (blue_data[3] as i32 - blue_data[4] as i32).abs();
        assert!(
            red_chroma < 30,
            "red pixel was not desaturated: {:?}",
            &blue_data[3..6]
        );
    }

    #[test]
    fn test_parse_cube_lut_reorders_r_fastest_to_b_fastest() {
        // 2x2x2 cube：输出 (0, G_in, B_in) 以测试轴顺序重排是否正确（去除 R 通道）
        let cube = "\
# comment
TITLE \"Test Strip Red\"
LUT_3D_SIZE 2
DOMAIN_MIN 0.0 0.0 0.0
DOMAIN_MAX 1.0 1.0 1.0
0.0 0.0 0.0
0.0 0.0 0.0
0.0 1.0 0.0
0.0 1.0 0.0
0.0 0.0 1.0
0.0 0.0 1.0
0.0 1.0 1.0
0.0 1.0 1.0
";
        let ext = parse_cube_lut(cube, "strip_red").expect("should parse 2x2x2 cube");
        assert_eq!(ext.size, 2);
        assert_eq!(ext.name, "strip_red");

        let mut filter = ColorFilter::new(ColorFilterPreset::Original);
        filter.lut_size = ext.size;
        filter.lut = ext.lut;
        filter.active_external = Some(0);
        // 避免受宿主机 ~/.config/vtplay/luts 下真实文件数量影响
        let mut px = vec![240, 128, 64];
        filter.apply_in_place(&mut px);
        assert!(px[0] <= 1, "R should be stripped to ~0, got {:?}", px);
        assert!(
            (px[1] as i32 - 128).abs() <= 2,
            "G should stay ~128, got {:?}",
            px
        );
        assert!(
            (px[2] as i32 - 64).abs() <= 2,
            "B should stay ~64, got {:?}",
            px
        );
    }

    #[test]
    fn test_parse_cube_rejects_1d_lut() {
        let cube = "LUT_1D_SIZE 256\n0.0 0.0 0.0\n";
        assert!(parse_cube_lut(cube, "bad").is_err());
    }

    #[test]
    fn test_parallel_lut_matches_sequential_exactly() {
        let filter = ColorFilter::new(ColorFilterPreset::CustomHue);
        let mut seq: Vec<u8> = (0..1000 * 500 * 3).map(|i| ((i * 73) % 256) as u8).collect();
        let mut par = seq.clone();
        super::apply_lut_tetrahedral_slice(&filter.lut, filter.lut_size, &mut seq);
        filter.apply_in_place(&mut par);
        assert_eq!(seq, par);
    }
}

/// 3D LUT 定点四面体插值（每像素仅读取 4 个角点、做 3 次插值）
fn apply_lut_tetrahedral_slice(lut: &[[u8; 3]], lut_n: usize, rgb_data: &mut [u8]) {
    let max_idx = (lut_n - 1) as u32;
    let stride_r = lut_n * lut_n;
    let stride_g = lut_n;

    for px in rgb_data.chunks_exact_mut(3) {
        let r = px[0] as u32;
        let g = px[1] as u32;
        let b = px[2] as u32;

        let sr = r * max_idx;
        let sg = g * max_idx;
        let sb = b * max_idx;

        let r0 = (sr / 255).min(max_idx - 1) as usize;
        let g0 = (sg / 255).min(max_idx - 1) as usize;
        let b0 = (sb / 255).min(max_idx - 1) as usize;

        let fr = (sr - (r0 as u32) * 255) as i32;
        let fg = (sg - (g0 as u32) * 255) as i32;
        let fb = (sb - (b0 as u32) * 255) as i32;

        let base = r0 * stride_r + g0 * stride_g + b0;
        let c000 = lut[base];
        let c111 = lut[base + stride_r + stride_g + 1];

        let (c_a, c_b, w1, w2, w3) = if fr >= fg {
            if fg >= fb {
                (lut[base + stride_r], lut[base + stride_r + stride_g], fr, fg, fb)
            } else if fr >= fb {
                (lut[base + stride_r], lut[base + stride_r + 1], fr, fb, fg)
            } else {
                (lut[base + 1], lut[base + stride_r + 1], fb, fr, fg)
            }
        } else if fb > fg {
            (lut[base + 1], lut[base + stride_g + 1], fb, fg, fr)
        } else if fb > fr {
            (lut[base + stride_g], lut[base + stride_g + 1], fg, fb, fr)
        } else {
            (lut[base + stride_g], lut[base + stride_r + stride_g], fg, fr, fb)
        };

        for ch in 0..3 {
            let p0 = c000[ch] as i32;
            let pa = c_a[ch] as i32;
            let pb = c_b[ch] as i32;
            let p1 = c111[ch] as i32;
            let v = p0 * 255 + (pa - p0) * w1 + (pb - pa) * w2 + (p1 - pb) * w3;
            px[ch] = ((v + 127) / 255).clamp(0, 255) as u8;
        }
    }
}
