// Kitty 终端图形协议渲染器（支持 POSIX 共享内存 t=s 零拷贝直刷 + 启动 a=q 自动探测 + Base64 无缝回退）
use crate::error::Result;
use crate::render::Layout;
use crate::render::buffer::RgbFrame;
use std::ffi::CString;
use std::io::Write;
use std::ptr;
use std::time::{Duration, Instant};

/// Kitty 协议直接流式传输分块大小
const CHUNK_SIZE: usize = 4096;
const PROBE_IMAGE_ID: u32 = 31337;

/// Kitty 图形渲染器（优先使用 POSIX 共享内存 t=s 零拷贝，不支持时自动无缝回退 Base64 a=T）
pub struct KittyRenderer {
    b64_buf: Vec<u8>,
    shm_supported: bool,
    frame_seq: u64,
    pid: u32,
}

impl KittyRenderer {
    pub fn new() -> Self {
        Self {
            b64_buf: Vec::with_capacity(4 * 1024 * 1024),
            shm_supported: false,
            frame_seq: 0,
            pid: std::process::id(),
        }
    }

    /// 在终端 Raw Mode 下探测是否支持 Kitty POSIX 共享内存传输 (t=s)
    /// 仅当终端明确回复 `OK` 时启用，SSH/容器或不支持的终端自动保持 Base64 回退
    pub fn probe_shm_support<W: Write>(&mut self, writer: &mut W) -> bool {
        let probe_name = format!("/vtplay_probe_{}", self.pid);
        let Some(c_name) = CString::new(probe_name.as_str()).ok() else {
            return false;
        };

        let sample = [0u8; 3];
        if !write_shm_segment(&c_name, &sample) {
            return false;
        }

        self.b64_buf.clear();
        fast_base64_encode_into(probe_name.as_bytes(), &mut self.b64_buf);
        let b64_name = std::str::from_utf8(&self.b64_buf).unwrap_or("");

        let _ = write!(
            writer,
            "\x1b_Gi={PROBE_IMAGE_ID},a=q,t=s,f=24,s=1,v=1;{b64_name}\x1b\\"
        );
        let _ = writer.flush();

        let supported = poll_kitty_query_ok(PROBE_IMAGE_ID, Duration::from_millis(120));
        unsafe {
            libc::shm_unlink(c_name.as_ptr());
        }
        self.shm_supported = supported;
        log::info!(
            "Kitty 共享内存 (t=s) 探测结果: {}",
            if supported {
                "支持 (已启用零拷贝)"
            } else {
                "不支持 (使用 Base64 回退)"
            }
        );
        supported
    }

    pub fn is_shm_enabled(&self) -> bool {
        self.shm_supported
    }

    /// 通过 Kitty 图形转义序列渲染原始 RGB 图像（按 Layout 精确居中）
    pub fn render<W: Write>(
        &mut self,
        frame: &RgbFrame,
        layout: &Layout,
        writer: &mut W,
    ) -> Result<()> {
        if frame.width == 0
            || frame.height == 0
            || layout.render_cols == 0
            || layout.render_rows == 0
        {
            return Ok(());
        }

        let start_row = layout.pad_y + 1;
        let start_col = layout.pad_x + 1;

        if self.shm_supported && self.try_render_shm(frame, layout, start_row, start_col, writer)? {
            return Ok(());
        }

        // 回退路径：原地快速 Base64 编码 + a=T 分块直刷
        self.b64_buf.clear();
        fast_base64_encode_into(&frame.data, &mut self.b64_buf);
        write!(writer, "\x1b[{start_row};{start_col}H")?;
        self.stream_chunks(
            writer,
            frame.width,
            frame.height,
            layout.render_cols,
            layout.render_rows,
        )?;

        Ok(())
    }

    fn try_render_shm<W: Write>(
        &mut self,
        frame: &RgbFrame,
        layout: &Layout,
        start_row: u16,
        start_col: u16,
        writer: &mut W,
    ) -> Result<bool> {
        self.frame_seq += 1;
        let shm_name = format!("/vtplay_{}_{}", self.pid, self.frame_seq);
        let Ok(c_name) = CString::new(shm_name.as_str()) else {
            return Ok(false);
        };

        if !write_shm_segment(&c_name, &frame.data) {
            return Ok(false);
        }

        self.b64_buf.clear();
        fast_base64_encode_into(shm_name.as_bytes(), &mut self.b64_buf);
        let b64_name = std::str::from_utf8(&self.b64_buf).unwrap_or("");

        write!(
            writer,
            "\x1b[{start_row};{start_col}H\x1b_Ga=T,t=s,f=24,s={},v={},c={},r={},z=-2,C=1,q=2;{b64_name}\x1b\\",
            frame.width, frame.height, layout.render_cols, layout.render_rows
        )?;

        // 兜底清理：若 8 帧前的临时快递盒仍未被终端 unlink（如跳帧），顺手回收防止 /dev/shm 堆积
        if self.frame_seq > 8 {
            let stale_name = format!("/vtplay_{}_{}", self.pid, self.frame_seq - 8);
            if let Ok(c_stale) = CString::new(stale_name) {
                unsafe {
                    libc::shm_unlink(c_stale.as_ptr());
                }
            }
        }

        Ok(true)
    }

    /// 将 Base64 数据分块直接流式写入输出流（a=T），零临时分配
    fn stream_chunks<W: Write>(
        &self,
        writer: &mut W,
        img_w: u32,
        img_h: u32,
        render_cols: u16,
        render_rows: u16,
    ) -> Result<()> {
        let total_len = self.b64_buf.len();
        let mut offset = 0;
        let mut is_first = true;

        while offset < total_len {
            let end = (offset + CHUNK_SIZE).min(total_len);
            let is_last = end == total_len;
            let m_flag = if is_last { 0 } else { 1 };

            if is_first {
                write!(
                    writer,
                    "\x1b_Ga=T,f=24,s={img_w},v={img_h},c={render_cols},r={render_rows},z=-2,C=1,q=2,m={m_flag};"
                )?;
                is_first = false;
            } else {
                write!(writer, "\x1b_Gm={m_flag};")?;
            }

            writer.write_all(&self.b64_buf[offset..end])?;
            writer.write_all(b"\x1b\\")?;

            offset = end;
        }

        Ok(())
    }
}

impl Drop for KittyRenderer {
    fn drop(&mut self) {
        let prefix = format!("vtplay_{}_", self.pid);
        if let Ok(entries) = std::fs::read_dir("/dev/shm") {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let s = name.to_string_lossy();
                if s.starts_with(&prefix) {
                    let shm_path = format!("/{s}");
                    if let Ok(c_path) = CString::new(shm_path) {
                        unsafe {
                            libc::shm_unlink(c_path.as_ptr());
                        }
                    }
                }
            }
        }
    }
}

/// 创建并写入一次性 POSIX 共享内存段（写完即 munmap + close，由终端读后自行 shm_unlink）
fn write_shm_segment(c_name: &CString, data: &[u8]) -> bool {
    if data.is_empty() {
        return false;
    }
    unsafe {
        let fd = libc::shm_open(
            c_name.as_ptr(),
            libc::O_CREAT | libc::O_EXCL | libc::O_RDWR,
            0o600,
        );
        if fd < 0 {
            return false;
        }
        if libc::ftruncate(fd, data.len() as libc::off_t) != 0 {
            libc::close(fd);
            libc::shm_unlink(c_name.as_ptr());
            return false;
        }
        let ptr = libc::mmap(
            ptr::null_mut(),
            data.len(),
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_SHARED,
            fd,
            0,
        );
        libc::close(fd);
        if ptr == libc::MAP_FAILED {
            libc::shm_unlink(c_name.as_ptr());
            return false;
        }
        ptr::copy_nonoverlapping(data.as_ptr(), ptr as *mut u8, data.len());
        libc::munmap(ptr, data.len());
        true
    }
}

/// 轮询 stdin 等待 Kitty `a=q` 探测响应 `\x1b_Gi=<id>;OK\x1b\\`
fn poll_kitty_query_ok(query_id: u32, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    let mut acc = Vec::with_capacity(128);
    let expected = format!("\x1b_Gi={query_id};OK\x1b\\");
    let err_prefix = format!("\x1b_Gi={query_id};");

    while Instant::now() < deadline {
        let rem_ms = deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
            .min(50) as i32;
        let mut pfd = libc::pollfd {
            fd: libc::STDIN_FILENO,
            events: libc::POLLIN,
            revents: 0,
        };
        let rc = unsafe { libc::poll(&mut pfd, 1, rem_ms) };
        if rc <= 0 || (pfd.revents & libc::POLLIN) == 0 {
            continue;
        }
        let mut buf = [0u8; 128];
        let n = unsafe {
            libc::read(
                libc::STDIN_FILENO,
                buf.as_mut_ptr() as *mut libc::c_void,
                buf.len(),
            )
        };
        if n <= 0 {
            break;
        }
        acc.extend_from_slice(&buf[..n as usize]);
        let text = String::from_utf8_lossy(&acc);
        if text.contains(&expected) {
            return true;
        }
        if text.contains(&err_prefix) && text.contains("\x1b\\") {
            return false;
        }
        if acc.len() > 512 {
            break;
        }
    }
    false
}

/// 高性能原地 Base64 编码器（复用预分配缓冲，零堆内存重分配）
pub(crate) fn fast_base64_encode_into(input: &[u8], out: &mut Vec<u8>) {
    const CHARSET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let needed = (input.len() + 2) / 3 * 4;
    out.resize(needed, 0);

    let chunks = input.chunks_exact(3);
    let rem = chunks.remainder();
    let mut idx = 0;

    for chunk in chunks {
        let n = ((chunk[0] as usize) << 16) | ((chunk[1] as usize) << 8) | (chunk[2] as usize);
        out[idx] = CHARSET[(n >> 18) & 0x3F];
        out[idx + 1] = CHARSET[(n >> 12) & 0x3F];
        out[idx + 2] = CHARSET[(n >> 6) & 0x3F];
        out[idx + 3] = CHARSET[n & 0x3F];
        idx += 4;
    }

    match rem.len() {
        1 => {
            let n = (rem[0] as usize) << 16;
            out[idx] = CHARSET[(n >> 18) & 0x3F];
            out[idx + 1] = CHARSET[(n >> 12) & 0x3F];
            out[idx + 2] = b'=';
            out[idx + 3] = b'=';
        }
        2 => {
            let n = ((rem[0] as usize) << 16) | ((rem[1] as usize) << 8);
            out[idx] = CHARSET[(n >> 18) & 0x3F];
            out[idx + 1] = CHARSET[(n >> 12) & 0x3F];
            out[idx + 2] = CHARSET[(n >> 6) & 0x3F];
            out[idx + 3] = b'=';
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_shm_segment_write_and_unlink() {
        let name = format!("/vtplay_unit_test_{}", std::process::id());
        let c_name = CString::new(name.as_str()).unwrap();
        let data = vec![42u8; 1024];
        assert!(write_shm_segment(&c_name, &data));
        let path = format!("/dev/shm{name}");
        assert!(std::path::Path::new(&path).exists());
        unsafe {
            assert_eq!(libc::shm_unlink(c_name.as_ptr()), 0);
        }
        assert!(!std::path::Path::new(&path).exists());
    }
}
