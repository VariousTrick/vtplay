// FFmpeg 音频流解码与重采样模块
use crate::error::{Result, VtplayError};
use ffmpeg_next::Packet;
use ffmpeg_next::channel_layout::ChannelLayout;
use ffmpeg_next::codec::context::Context;
use ffmpeg_next::format::Sample;
use ffmpeg_next::software::resampling::Context as Resampler;
use ffmpeg_next::util::frame::Audio as AudioFrame;

/// 音频解码与重采样器
pub struct AudioDecoder {
    decoder: ffmpeg_next::decoder::Audio,
    resampler: Option<Resampler>,
    time_base: f64,
    target_sample_rate: u32,
    target_channels: u16,
}

// SAFETY: AudioDecoder 独占底层的解码器句柄与 SwrContext
unsafe impl Send for AudioDecoder {}

impl AudioDecoder {
    /// 初始化音频解码器并设定目标播放采样率（如 48000Hz 立体声）
    pub fn new(
        stream: &ffmpeg_next::Stream,
        target_sample_rate: u32,
        target_channels: u16,
    ) -> Result<Self> {
        let codec_ctx = Context::from_parameters(stream.parameters())
            .map_err(|e| VtplayError::AudioError(format!("创建音频解码上下文失败: {e}")))?;

        let decoder = codec_ctx
            .decoder()
            .audio()
            .map_err(|e| VtplayError::AudioError(format!("打开音频解码器失败: {e}")))?;

        let time_base = f64::from(stream.time_base());

        Ok(Self {
            decoder,
            resampler: None,
            time_base,
            target_sample_rate,
            target_channels,
        })
    }

    /// 解码数据包并同时返回首个解码 AudioFrame 的真实 PTS（秒）与立体声 F32 PCM 采样
    pub fn decode_packet_with_pts(&mut self, packet: &Packet) -> Result<(Option<f64>, Vec<f32>)> {
        self.decoder
            .send_packet(packet)
            .map_err(|e| VtplayError::AudioError(format!("发送音频数据包失败: {e}")))?;

        let mut first_pts: Option<f64> = None;
        let mut samples = Vec::new();
        let mut decoded = AudioFrame::empty();

        while self.decoder.receive_frame(&mut decoded).is_ok() {
            if first_pts.is_none() {
                first_pts = decoded.pts().map(|p| (p as f64) * self.time_base);
            }
            let resampled = self.resample_frame(&decoded)?;
            samples.extend(resampled);
        }

        Ok((first_pts, samples))
    }

    /// 解码数据包并重采样为标准立体声 F32 PCM 浮点采样数组
    #[allow(dead_code)]
    pub fn decode_packet(&mut self, packet: &Packet) -> Result<Vec<f32>> {
        let (_, samples) = self.decode_packet_with_pts(packet)?;
        Ok(samples)
    }

    /// 刷新音频解码器与重采样器状态（在 Seek 时重置内部缓冲，杜绝残留采样与 send_eof 毒化）
    pub fn flush(&mut self) {
        self.decoder.flush();
        self.resampler = None;
    }

    /// 将任意格式（如 AAC/MP3 各种采样率）重采样为目标格式
    fn resample_frame(&mut self, frame: &AudioFrame) -> Result<Vec<f32>> {
        if self.resampler.is_none() {
            let default_layout = ChannelLayout::default(self.target_channels as i32);
            let out_layout = if default_layout.bits() != 0 {
                default_layout
            } else if self.target_channels == 1 {
                ChannelLayout::MONO
            } else {
                ChannelLayout::STEREO
            };

            let resampler = Resampler::get(
                frame.format(),
                frame.channel_layout(),
                frame.rate(),
                Sample::F32(ffmpeg_next::format::sample::Type::Packed),
                out_layout,
                self.target_sample_rate,
            )
            .map_err(|e| VtplayError::AudioError(format!("初始化音频重采样器失败: {e}")))?;

            self.resampler = Some(resampler);
        }

        let resampler = self.resampler.as_mut().unwrap();
        let mut out_frame = AudioFrame::empty();

        resampler
            .run(frame, &mut out_frame)
            .map_err(|e| VtplayError::AudioError(format!("音频重采样执行失败: {e}")))?;

        let raw_bytes = out_frame.data(0);
        let valid_bytes =
            (out_frame.samples() * (self.target_channels as usize) * 4).min(raw_bytes.len());
        let samples = raw_bytes[..valid_bytes]
            .chunks_exact(4)
            .map(|chunk| f32::from_ne_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
            .collect();

        Ok(samples)
    }
}
