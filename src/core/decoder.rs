// FFmpeg 视频流解码与 libswscale 色彩空间缩放模块（支持通用硬件解码与自动软解回退）
use crate::config::HwdecMode;
use crate::error::{Result, VtplayError};
use crate::render::buffer::RgbFrame;
use ffmpeg_next::Packet;
use ffmpeg_next::codec::context::Context;
use ffmpeg_next::ffi;
use ffmpeg_next::format::Pixel;
use ffmpeg_next::software::scaling::{context::Context as ScalerContext, flag::Flags};
use ffmpeg_next::util::frame::video::Video as VideoFrame;
use std::ffi::c_void;
use std::ptr;

/// 视频解码器封装
pub struct VideoDecoder {
    decoder: ffmpeg_next::decoder::Video,
    scaler: Option<ScalerContext>,
    scaler_src_format: Option<Pixel>,
    scaler_target_w: u32,
    scaler_target_h: u32,
    time_base: f64,
    source_w: u32,
    source_h: u32,
    hw_pix_fmt: Option<Pixel>,
    hw_backend_name: Option<&'static str>,
}

// SAFETY: VideoDecoder 独占底层的解码器句柄、AVBufferRef 与 SwsContext，在跨线程转移后由对应线程独占操作
unsafe impl Send for VideoDecoder {}

unsafe extern "C" fn select_hw_pix_fmt(
    ctx: *mut ffi::AVCodecContext,
    pix_fmts: *const ffi::AVPixelFormat,
) -> ffi::AVPixelFormat {
    let target = unsafe { (*ctx).opaque as isize as i32 };
    let mut p = pix_fmts;
    unsafe {
        while !p.is_null() && *p != ffi::AVPixelFormat::AV_PIX_FMT_NONE {
            if (*p as i32) == target {
                return *p;
            }
            p = p.add(1);
        }
        if !pix_fmts.is_null() {
            *pix_fmts
        } else {
            ffi::AVPixelFormat::AV_PIX_FMT_NONE
        }
    }
}

fn hw_candidates(mode: HwdecMode) -> &'static [(ffi::AVHWDeviceType, &'static str)] {
    match mode {
        HwdecMode::Auto => &[
            (ffi::AVHWDeviceType::AV_HWDEVICE_TYPE_VAAPI, "vaapi"),
            (ffi::AVHWDeviceType::AV_HWDEVICE_TYPE_CUDA, "cuda"),
            (ffi::AVHWDeviceType::AV_HWDEVICE_TYPE_VULKAN, "vulkan"),
        ],
        HwdecMode::Vaapi => &[(ffi::AVHWDeviceType::AV_HWDEVICE_TYPE_VAAPI, "vaapi")],
        HwdecMode::Cuda => &[(ffi::AVHWDeviceType::AV_HWDEVICE_TYPE_CUDA, "cuda")],
        HwdecMode::Vulkan => &[(ffi::AVHWDeviceType::AV_HWDEVICE_TYPE_VULKAN, "vulkan")],
        HwdecMode::No => &[],
    }
}

fn find_codec_hw_pix_fmt(
    codec: *const ffi::AVCodec,
    dev_type: ffi::AVHWDeviceType,
) -> Option<ffi::AVPixelFormat> {
    if codec.is_null() {
        return None;
    }
    let mut idx = 0;
    loop {
        let cfg = unsafe { ffi::avcodec_get_hw_config(codec, idx) };
        if cfg.is_null() {
            break;
        }
        let methods = unsafe { (*cfg).methods as u32 };
        let has_dev_ctx = (methods & ffi::AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX as u32) != 0;
        if has_dev_ctx && unsafe { (*cfg).device_type } == dev_type {
            return Some(unsafe { (*cfg).pix_fmt });
        }
        idx += 1;
    }
    None
}

impl VideoDecoder {
    /// 根据视频流参数与硬解偏好初始化解码器（硬件失败时自动无感回退 CPU 软解）
    pub fn new(stream: &ffmpeg_next::Stream, hwdec_mode: HwdecMode) -> Result<Self> {
        Self::from_parameters(
            &stream.parameters(),
            f64::from(stream.time_base()),
            hwdec_mode,
        )
    }

    /// 根据 Codec Parameters 与时间基准初始化解码器（支持运行时热重建切换硬/软解）
    pub fn from_parameters(
        params: &ffmpeg_next::codec::Parameters,
        time_base: f64,
        hwdec_mode: HwdecMode,
    ) -> Result<Self> {
        let mut chosen_hw: Option<(Pixel, &'static str)> = None;

        let decoder = if hwdec_mode != HwdecMode::No {
            let mut hw_decoder: Option<ffmpeg_next::decoder::Video> = None;

            for &(dev_type, label) in hw_candidates(hwdec_mode) {
                let Ok(mut codec_ctx) = Context::from_parameters(params.clone()) else {
                    continue;
                };
                let codec_id = codec_ctx.id();
                let raw_codec = unsafe { ffi::avcodec_find_decoder(codec_id.into()) };
                let Some(ffi_pix_fmt) = find_codec_hw_pix_fmt(raw_codec, dev_type) else {
                    continue;
                };

                let mut hw_dev_ctx: *mut ffi::AVBufferRef = ptr::null_mut();
                let ret = unsafe {
                    ffi::av_hwdevice_ctx_create(
                        &mut hw_dev_ctx,
                        dev_type,
                        ptr::null(),
                        ptr::null_mut(),
                        0,
                    )
                };
                if ret < 0 || hw_dev_ctx.is_null() {
                    continue;
                }

                unsafe {
                    let ctx_ptr = codec_ctx.as_mut_ptr();
                    (*ctx_ptr).hw_device_ctx = ffi::av_buffer_ref(hw_dev_ctx);
                    (*ctx_ptr).opaque = (ffi_pix_fmt as isize) as *mut c_void;
                    (*ctx_ptr).get_format = Some(select_hw_pix_fmt);
                    ffi::av_buffer_unref(&mut hw_dev_ctx);
                }

                if let Ok(opened) = codec_ctx.decoder().video() {
                    chosen_hw = Some((Pixel::from(ffi_pix_fmt), label));
                    hw_decoder = Some(opened);
                    log::info!("视频解码器已启用硬件加速: {label}");
                    break;
                }
            }

            if let Some(d) = hw_decoder {
                d
            } else {
                log::info!("硬件加速不可用或当前编码不支持，自动回退 CPU 软解");
                let codec_ctx = Context::from_parameters(params.clone()).map_err(|e| {
                    VtplayError::VideoDecodeError(format!("创建解码上下文失败: {e}"))
                })?;
                codec_ctx.decoder().video().map_err(|e| {
                    VtplayError::VideoDecodeError(format!("打开视频解码器失败: {e}"))
                })?
            }
        } else {
            let codec_ctx = Context::from_parameters(params.clone())
                .map_err(|e| VtplayError::VideoDecodeError(format!("创建解码上下文失败: {e}")))?;
            codec_ctx
                .decoder()
                .video()
                .map_err(|e| VtplayError::VideoDecodeError(format!("打开视频解码器失败: {e}")))?
        };

        let source_w = decoder.width();
        let source_h = decoder.height();

        Ok(Self {
            decoder,
            scaler: None,
            scaler_src_format: None,
            scaler_target_w: 0,
            scaler_target_h: 0,
            time_base,
            source_w,
            source_h,
            hw_pix_fmt: chosen_hw.map(|(p, _)| p),
            hw_backend_name: chosen_hw.map(|(_, l)| l),
        })
    }

    pub fn decode_label(&self) -> String {
        if let Some(name) = self.hw_backend_name {
            format!("H/W ({name})")
        } else {
            "S/W".to_string()
        }
    }

    pub fn source_width(&self) -> u32 {
        self.source_w
    }

    pub fn source_height(&self) -> u32 {
        self.source_h
    }

    #[allow(dead_code)]
    pub fn time_base(&self) -> f64 {
        self.time_base
    }

    /// 向解码器投递媒体数据包并提取解码后的 RGB 帧
    pub fn decode_packet(
        &mut self,
        packet: &Packet,
        target_w: u32,
        target_h: u32,
    ) -> Result<Vec<RgbFrame>> {
        self.decoder
            .send_packet(packet)
            .map_err(|e| VtplayError::VideoDecodeError(format!("发送数据包失败: {e}")))?;

        let mut frames = Vec::new();
        let mut decoded = VideoFrame::empty();

        while self.decoder.receive_frame(&mut decoded).is_ok() {
            if let Some(rgb_frame) = self.frame_to_rgb(&decoded, target_w, target_h)? {
                frames.push(rgb_frame);
            }
        }

        Ok(frames)
    }

    /// 仅将数据包推入解码器建立参考帧状态，完全跳过 swscale 色彩空间转换与像素缩放（极速预卷模式）
    #[allow(dead_code)]
    pub fn decode_packet_discard(&mut self, packet: &Packet) -> Result<()> {
        self.decoder
            .send_packet(packet)
            .map_err(|e| VtplayError::VideoDecodeError(format!("发送数据包失败: {e}")))?;

        let mut decoded = VideoFrame::empty();
        while self.decoder.receive_frame(&mut decoded).is_ok() {
            // 纯粹清空解码器缓冲建立参考帧，绝不跑任何 swscale 软件缩放！
        }

        Ok(())
    }

    /// 条件解码：仅对 PTS >= min_pts 的有效帧执行 RGB 转换，早于 min_pts 的前置帧就地丢弃（零无用缩放开销）
    pub fn decode_packet_from_pts(
        &mut self,
        packet: &Packet,
        min_pts: f64,
        target_w: u32,
        target_h: u32,
    ) -> Result<Vec<RgbFrame>> {
        self.decoder
            .send_packet(packet)
            .map_err(|e| VtplayError::VideoDecodeError(format!("发送数据包失败: {e}")))?;

        let mut frames = Vec::new();
        let mut decoded = VideoFrame::empty();

        while self.decoder.receive_frame(&mut decoded).is_ok() {
            let pts_secs = decoded
                .pts()
                .map(|pts| (pts as f64) * self.time_base)
                .unwrap_or(0.0);

            if pts_secs >= min_pts {
                if let Some(rgb_frame) = self.frame_to_rgb(&decoded, target_w, target_h)? {
                    frames.push(rgb_frame);
                }
            }
        }

        Ok(frames)
    }

    /// 刷新解码器状态（在 Seek 时重置解码器缓冲，杜绝 send_eof 毒化导致解码器无法继续解码）
    pub fn flush(&mut self) {
        self.decoder.flush();
    }

    /// 到达文件尾 (EOF) 时排空解码器内部重排缓冲（如 B 帧）并转换输出剩余尾帧，最后重置状态以备后续 Seek
    pub fn drain_eof(&mut self, target_w: u32, target_h: u32) -> Result<Vec<RgbFrame>> {
        let _ = self.decoder.send_eof();
        let mut frames = Vec::new();
        let mut decoded = VideoFrame::empty();

        while self.decoder.receive_frame(&mut decoded).is_ok() {
            if let Some(rgb_frame) = self.frame_to_rgb(&decoded, target_w, target_h)? {
                frames.push(rgb_frame);
            }
        }

        self.decoder.flush();
        Ok(frames)
    }

    /// 若当前帧为显存硬件帧则先回拷至系统内存，再统一交给 libswscale 缩放转 RGB24
    fn frame_to_rgb(
        &mut self,
        decoded: &VideoFrame,
        target_w: u32,
        target_h: u32,
    ) -> Result<Option<RgbFrame>> {
        if let Some(hw_fmt) = self.hw_pix_fmt {
            if decoded.format() == hw_fmt {
                let mut sw_frame = VideoFrame::empty();
                let ret = unsafe {
                    ffi::av_hwframe_transfer_data(sw_frame.as_mut_ptr(), decoded.as_ptr(), 0)
                };
                if ret < 0 {
                    return Ok(None);
                }
                sw_frame.set_pts(decoded.pts());
                return self.convert_to_rgb(&sw_frame, target_w, target_h);
            }
        }
        self.convert_to_rgb(decoded, target_w, target_h)
    }

    /// 使用 FFmpeg 内置 libswscale 将原生格式（如 YUV420P / NV12）高速转换为 RGB24 并缩放到目标大小
    fn convert_to_rgb(
        &mut self,
        frame: &VideoFrame,
        target_w: u32,
        target_h: u32,
    ) -> Result<Option<RgbFrame>> {
        if target_w == 0 || target_h == 0 {
            return Ok(None);
        }

        // 仅在源格式或目标尺寸变更时重新分配 Scaler，避免高频内存申请
        if self.scaler.is_none()
            || self.scaler_src_format != Some(frame.format())
            || self.scaler_target_w != target_w
            || self.scaler_target_h != target_h
        {
            let flags = if target_w < frame.width() / 2 {
                Flags::AREA | Flags::ACCURATE_RND
            } else {
                Flags::BICUBIC | Flags::ACCURATE_RND
            };

            let scaler = ScalerContext::get(
                frame.format(),
                frame.width(),
                frame.height(),
                Pixel::RGB24,
                target_w,
                target_h,
                flags,
            )
            .map_err(|e| VtplayError::VideoDecodeError(format!("初始化色彩转换器失败: {e}")))?;

            self.scaler = Some(scaler);
            self.scaler_src_format = Some(frame.format());
            self.scaler_target_w = target_w;
            self.scaler_target_h = target_h;
        }

        let scaler = self.scaler.as_mut().unwrap();
        let mut rgb_video_frame = VideoFrame::empty();

        scaler
            .run(frame, &mut rgb_video_frame)
            .map_err(|e| VtplayError::VideoDecodeError(format!("色彩空间转换失败: {e}")))?;

        let pts_secs = frame
            .pts()
            .map(|pts| (pts as f64) * self.time_base)
            .unwrap_or(0.0);

        // 去除 FFmpeg 内存对齐的 Stride 填充字节，将各行连续打包
        let stride = rgb_video_frame.stride(0);
        let row_bytes = (target_w as usize) * 3;
        let plane = rgb_video_frame.data(0);

        let mut data = Vec::with_capacity(row_bytes * (target_h as usize));
        for y in 0..(target_h as usize) {
            let start = y * stride;
            let end = start + row_bytes;
            if end <= plane.len() {
                data.extend_from_slice(&plane[start..end]);
            }
        }

        Ok(Some(RgbFrame {
            width: target_w,
            height: target_h,
            data,
            pts: pts_secs,
        }))
    }
}
