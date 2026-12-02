// 参照 MPV 架构的独立音频解码与时钟对齐管线
// 设计原则：
// 1. 压缩包统一缓存（音频回看历史 + 待解码队列），仅维持 ~1.5s 已解码 PCM 水位；
// 2. HardSeek / SnapTo 每次仅重置一次硬件输出流（Cork 态），不再重复销毁重建；
// 3. 以解码器真实吐出的 AudioFrame::pts() 校准 AudioPlayer 基准时间戳（set_base_pts），避免包 PTS 与帧 PTS 偏移。
use crate::audio::{AudioDecoder, AudioPlayer};
use ffmpeg_next::Packet;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::Receiver;
use std::thread;
use std::time::Duration;

/// 音频按需解码线程控制指令
#[derive(Debug, Clone, Copy)]
pub(crate) enum AudioCmd {
    /// 底层 Demuxer 断流重寻址：清空旧包，等待视频首帧 SnapTo 对齐
    HardSeek(f64, u64),
    /// 视频首帧确定（来自起播、HardSeek 首帧或缓存内 FastForward）：立即将音频包读指针切至 snap_pts
    SnapTo(f64, u64),
    Stop,
}

fn sub_buffered(buffered_bytes: &AtomicUsize, sz: usize) {
    let _ = buffered_bytes.try_update(Ordering::Relaxed, Ordering::Relaxed, |b| {
        Some(b.saturating_sub(sz))
    });
}

/// 独立音频按需解码与硬件输出循环
pub(crate) fn run_audio_worker(
    mut decoder: AudioDecoder,
    player: Arc<AudioPlayer>,
    packet_rx: Receiver<(u64, f64, Packet)>,
    cmd_rx: Receiver<AudioCmd>,
    buffered_bytes: Arc<AtomicUsize>,
    max_history_bytes: usize,
    running: Arc<AtomicBool>,
) {
    let mut current_epoch = 0u64;
    let mut awaiting_video_snap = true;
    let mut awaiting_first_frame_pts = true;
    let mut audio_err_count: u64 = 0;
    let mut discard_before_pts: Option<f64> = None;

    let mut history_packets: VecDeque<(f64, Packet)> = VecDeque::new();
    let mut history_bytes: usize = 0;
    // (epoch, pts, packet, counted_in_buffered_bytes)
    let mut staging_packets: VecDeque<(u64, f64, Packet, bool)> = VecDeque::new();

    while running.load(Ordering::Relaxed) {
        while let Ok(cmd) = cmd_rx.try_recv() {
            match cmd {
                AudioCmd::Stop => {
                    running.store(false, Ordering::Relaxed);
                    return;
                }
                AudioCmd::HardSeek(pts, generation) => {
                    current_epoch = generation;
                    decoder.flush();
                    history_packets.clear();
                    history_bytes = 0;
                    for (_, _, pkt, counted) in staging_packets.drain(..) {
                        if counted {
                            sub_buffered(&buffered_bytes, pkt.size());
                        }
                    }
                    while let Ok((ep, pkt_pts, pkt)) = packet_rx.try_recv() {
                        if ep >= current_epoch {
                            staging_packets.push_back((ep, pkt_pts, pkt, true));
                        } else {
                            sub_buffered(&buffered_bytes, pkt.size());
                        }
                    }
                    player.seek_to(pts);
                    awaiting_video_snap = true;
                    awaiting_first_frame_pts = true;
                    discard_before_pts = None;
                }
                AudioCmd::SnapTo(snap_pts, generation) => {
                    if generation < current_epoch {
                        continue;
                    }
                    decoder.flush();
                    // 仅此处重建一次 Cork 态硬件流，随后首帧解码只更新 base_pts，避免重复建流
                    player.seek_to(snap_pts);
                    awaiting_video_snap = false;
                    awaiting_first_frame_pts = true;

                    let cutoff = (snap_pts - 0.04).max(0.0);
                    discard_before_pts = Some(cutoff);

                    while let Ok((ep, pts, pkt)) = packet_rx.try_recv() {
                        staging_packets.push_back((ep, pts, pkt, true));
                    }

                    let mut all_packets: VecDeque<(f64, Packet, bool)> = VecDeque::new();
                    for (p, pkt) in history_packets.drain(..) {
                        all_packets.push_back((p, pkt, false));
                    }
                    history_bytes = 0;

                    for (ep, pts, pkt, counted) in staging_packets.drain(..) {
                        if ep >= current_epoch {
                            all_packets.push_back((pts, pkt, counted));
                        } else if counted {
                            sub_buffered(&buffered_bytes, pkt.size());
                        }
                    }

                    let mut start_idx = all_packets.len();

                    for (i, (pts, _, _)) in all_packets.iter().enumerate() {
                        if *pts >= cutoff {
                            start_idx = i;
                            break;
                        }
                    }

                    for _ in 0..start_idx {
                        if let Some((p, pkt, counted)) = all_packets.pop_front() {
                            if counted {
                                sub_buffered(&buffered_bytes, pkt.size());
                            }
                            history_bytes += pkt.size();
                            history_packets.push_back((p, pkt));
                        }
                    }
                    for (p, pkt, counted) in all_packets {
                        staging_packets.push_back((current_epoch, p, pkt, counted));
                    }

                    trim_history(&mut history_packets, &mut history_bytes, max_history_bytes);
                }
            }
        }

        // 在起播或 HardSeek 尚未收到视频首帧 PTS 前暂存音频包，绝不抢跑出声
        if awaiting_video_snap {
            while let Ok((ep, pts, pkt)) = packet_rx.try_recv() {
                staging_packets.push_back((ep, pts, pkt, true));
            }
            thread::sleep(Duration::from_millis(5));
            continue;
        }

        // 维持 ~1.5s 已解码 PCM 水位；超出则暂存压缩包并小睡，绝不阻塞 Demuxer
        if player.buffered_duration() >= 1.5 {
            while let Ok((ep, pts, pkt)) = packet_rx.try_recv() {
                staging_packets.push_back((ep, pts, pkt, true));
            }
            thread::sleep(Duration::from_millis(10));
            continue;
        }

        let next_pkt = if let Some(item) = staging_packets.pop_front() {
            Some(item)
        } else {
            packet_rx
                .recv_timeout(Duration::from_millis(15))
                .ok()
                .map(|(ep, pts, pkt)| (ep, pts, pkt, true))
        };

        let Some((epoch, pkt_pts, pkt, counted)) = next_pkt else {
            continue;
        };
        if counted {
            sub_buffered(&buffered_bytes, pkt.size());
        }
        if epoch < current_epoch {
            continue;
        }

        if let Some(cutoff) = discard_before_pts {
            if pkt_pts < cutoff {
                push_history(
                    &mut history_packets,
                    &mut history_bytes,
                    max_history_bytes,
                    pkt_pts,
                    pkt,
                );
                continue;
            }
            discard_before_pts = None;
        }

        match decoder.decode_packet_with_pts(&pkt) {
            Ok((frame_pts, samples)) => {
                if !samples.is_empty() {
                    if awaiting_first_frame_pts {
                        let true_pts = frame_pts.unwrap_or(pkt_pts);
                        player.set_base_pts(true_pts);
                        awaiting_first_frame_pts = false;
                    }
                    player.push_samples(&samples);
                }
            }
            Err(e) => {
                audio_err_count += 1;
                if audio_err_count <= 5 || audio_err_count % 50 == 0 {
                    log::warn!("音频解码异常 (累计 {} 次): {}", audio_err_count, e);
                }
            }
        }

        push_history(
            &mut history_packets,
            &mut history_bytes,
            max_history_bytes,
            pkt_pts,
            pkt,
        );
    }
}

fn push_history(
    history_packets: &mut VecDeque<(f64, Packet)>,
    history_bytes: &mut usize,
    max_history_bytes: usize,
    pts: f64,
    pkt: Packet,
) {
    *history_bytes += pkt.size();
    history_packets.push_back((pts, pkt));
    trim_history(history_packets, history_bytes, max_history_bytes);
}

fn trim_history(
    history_packets: &mut VecDeque<(f64, Packet)>,
    history_bytes: &mut usize,
    max_history_bytes: usize,
) {
    while *history_bytes > max_history_bytes && history_packets.len() > 10 {
        if let Some((_, old)) = history_packets.pop_front() {
            *history_bytes = history_bytes.saturating_sub(old.size());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sub_buffered_saturates_without_underflow() {
        let buf = AtomicUsize::new(1024);
        sub_buffered(&buf, 400);
        assert_eq!(buf.load(Ordering::Relaxed), 624);
        sub_buffered(&buf, 2000);
        assert_eq!(buf.load(Ordering::Relaxed), 0);
    }
}
