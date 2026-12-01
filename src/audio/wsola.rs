// 纯 Rust 实时 WSOLA (Waveform Similarity Overlap-Add) 变速不变调处理器
// 特性：零外部 C++ 依赖、12ms 帧长 50% Hann 窗无纹波叠加、毫秒级动态变速响应
use std::collections::VecDeque;
use std::f32::consts::PI;

pub struct WsolaProcessor {
    channels: usize,
    hop_out: usize,
    win_frames: usize,
    search_radius: usize,
    hann_up: Vec<f32>,
    in_buf: Vec<f32>,
    out_buf: VecDeque<f32>,
    prev_tail: Vec<f32>,
    has_prev: bool,
    frac_pos: f64,
}

impl WsolaProcessor {
    pub fn new(sample_rate: u32, channels: u16) -> Self {
        let ch = (channels as usize).max(1);
        let sr = sample_rate.max(8000) as usize;
        let hop_out = ((sr * 12) / 1000).max(64);
        let win_frames = hop_out * 2;
        let search_radius = ((sr * 8) / 1000).max(16);

        let mut hann_up = Vec::with_capacity(hop_out);
        for i in 0..hop_out {
            let phase = PI * (i as f32) / (hop_out as f32);
            hann_up.push(0.5 * (1.0 - phase.cos()));
        }

        Self {
            channels: ch,
            hop_out,
            win_frames,
            search_radius,
            hann_up,
            in_buf: Vec::with_capacity((win_frames + search_radius * 2) * ch),
            out_buf: VecDeque::with_capacity(win_frames * ch),
            prev_tail: vec![0.0; hop_out * ch],
            has_prev: false,
            frac_pos: 0.0,
        }
    }

    pub fn reset(&mut self) {
        self.in_buf.clear();
        self.out_buf.clear();
        self.prev_tail.fill(0.0);
        self.has_prev = false;
        self.frac_pos = 0.0;
    }

    /// 从上游音频环形队列消费原始 PCM，输出指定数量变速不变调采样到 `dst`。
    /// 返回：(实际写入 dst 的采样数, 本次从 src 消费的原始媒体采样数)
    pub fn render_into(
        &mut self,
        src: &mut VecDeque<f32>,
        hist: Option<&mut VecDeque<f32>>,
        dst: &mut [f32],
        gain: f32,
        speed: f64,
    ) -> (usize, usize) {
        let ch = self.channels;
        let speed = speed.clamp(0.20, 4.00);
        let max_hist_samples = 48000 * ch * 60; // 由外层控制上限，这里仅作追加
        let mut hist_opt = hist;
        let mut src_consumed_samples = 0usize;

        // 每个 WSOLA 步进需要的最大前瞻帧数
        let max_step_frames = ((self.hop_out as f64) * speed).ceil() as usize;
        let min_needed_frames = self.win_frames + self.search_radius * 2 + max_step_frames + 8;

        while self.out_buf.len() < dst.len() {
            let need_samples = min_needed_frames * ch;
            if self.in_buf.len() < need_samples {
                let want = need_samples - self.in_buf.len();
                let avail = src.len().min(want);
                if avail > 0 {
                    for _ in 0..avail {
                        if let Some(s) = src.pop_front() {
                            self.in_buf.push(s);
                            if let Some(h) = hist_opt.as_deref_mut() {
                                h.push_back(s);
                            }
                            src_consumed_samples += 1;
                        }
                    }
                    if let Some(h) = hist_opt.as_deref_mut() {
                        if h.len() > max_hist_samples {
                            let excess = h.len() - max_hist_samples;
                            h.drain(0..excess);
                        }
                    }
                }
            }

            let avail_frames = self.in_buf.len() / ch;
            if avail_frames < self.win_frames + 2 {
                // 上游暂时不足一个完整窗口，先退出循环用已有 out_buf 填充
                break;
            }

            if !self.has_prev {
                // 首帧直接取窗口后半段作为初始 prev_tail，输出前半段
                for f in 0..self.hop_out {
                    for c in 0..ch {
                        self.out_buf.push_back(self.in_buf[f * ch + c]);
                    }
                }
                let tail_start = self.hop_out * ch;
                let tail_end = self.win_frames * ch;
                self.prev_tail
                    .copy_from_slice(&self.in_buf[tail_start..tail_end]);
                self.has_prev = true;
                self.frac_pos = self.hop_out as f64 * speed;
                let advance_frames = self.frac_pos.floor() as usize;
                self.frac_pos -= advance_frames as f64;
                let drain_n = (advance_frames * ch).min(self.in_buf.len());
                self.in_buf.drain(0..drain_n);
                continue;
            }

            // 在 [0 .. search_radius*2] 范围内找与 prev_tail 最相似的起点（归一化相关）
            let max_start = avail_frames.saturating_sub(self.win_frames);
            let search_limit = max_start.min(self.search_radius * 2);
            let best_start = self.find_best_alignment(search_limit);

            // 50% Hann 窗 Overlap-Add 输出 hop_out 帧
            for f in 0..self.hop_out {
                let w_up = self.hann_up[f];
                let w_down = 1.0 - w_up;
                let in_f = best_start + f;
                for c in 0..ch {
                    let prev_s = self.prev_tail[f * ch + c];
                    let curr_s = self.in_buf[in_f * ch + c];
                    self.out_buf.push_back(prev_s * w_down + curr_s * w_up);
                }
            }

            // 保存新窗口的后半段作为下一次的 prev_tail
            let tail_start = (best_start + self.hop_out) * ch;
            let tail_end = (best_start + self.win_frames) * ch;
            self.prev_tail
                .copy_from_slice(&self.in_buf[tail_start..tail_end]);

            // 推进输入指针（按 hop_out * speed）
            self.frac_pos += self.hop_out as f64 * speed;
            let advance_frames = self.frac_pos.floor() as usize;
            self.frac_pos -= advance_frames as f64;
            let drain_n = (advance_frames * ch).min(self.in_buf.len());
            self.in_buf.drain(0..drain_n);
        }

        let mut written = 0usize;
        for sample in dst.iter_mut() {
            if let Some(s) = self.out_buf.pop_front() {
                *sample = (s * gain).clamp(-1.0, 1.0);
                written += 1;
            } else {
                *sample = 0.0;
            }
        }

        (written, src_consumed_samples)
    }

    /// 粗搜步长=2 帧寻找与 `prev_tail` 波形最吻合的拼接起点（极低 CPU 开销）
    fn find_best_alignment(&self, search_limit: usize) -> usize {
        if search_limit == 0 {
            return 0;
        }
        let ch = self.channels;
        let cmp_frames = self.hop_out.min(96);
        let mut best_idx = 0usize;
        let mut best_score = f32::NEG_INFINITY;

        // 步长为 2 帧采样对比，约 < 20 微秒即可完成
        for cand in (0..=search_limit).step_by(2) {
            let mut dot = 0.0f32;
            let mut energy = 1e-6f32;
            for f in (0..cmp_frames).step_by(2) {
                let p = self.prev_tail[f * ch];
                let q = self.in_buf[(cand + f) * ch];
                dot += p * q;
                energy += q * q;
            }
            let score = dot / energy.sqrt();
            if score > best_score {
                best_score = score;
                best_idx = cand;
            }
        }
        best_idx
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_wsola_speed_2x_and_half_x() {
        let sr = 48000u32;
        let ch = 2u16;
        let total_frames = 48000usize; // 1 second
        let mut src_fast: VecDeque<f32> = VecDeque::with_capacity(total_frames * 2);
        for f in 0..total_frames {
            let s = (2.0 * PI * 440.0 * (f as f32) / (sr as f32)).sin() * 0.5;
            src_fast.push_back(s);
            src_fast.push_back(s);
        }
        let mut src_slow = src_fast.clone();

        let mut w_fast = WsolaProcessor::new(sr, ch);
        let mut out_fast = vec![0.0f32; 24000 * 2]; // 0.5s output at 2.0x should consume ~1.0s input
        let (written_f, consumed_f) =
            w_fast.render_into(&mut src_fast, None, &mut out_fast, 1.0, 2.0);
        assert!(written_f >= 44000 && written_f <= out_fast.len());
        assert!(consumed_f > 75000 && consumed_f <= total_frames * 2);
        assert!(out_fast.iter().all(|v| v.is_finite()));

        let mut w_slow = WsolaProcessor::new(sr, ch);
        let mut out_slow = vec![0.0f32; 24000 * 2]; // 0.5s output at 0.5x should consume ~0.25s input
        let (written_s, consumed_s) =
            w_slow.render_into(&mut src_slow, None, &mut out_slow, 1.0, 0.5);
        assert_eq!(written_s, out_slow.len());
        assert!(consumed_s > 15000 && consumed_s < 40000);
        assert!(out_slow.iter().all(|v| v.is_finite()));
    }
}
