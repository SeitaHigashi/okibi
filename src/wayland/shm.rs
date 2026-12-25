use std::ffi::CString;
use std::fs::File;
use std::os::fd::{AsFd, FromRawFd};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_shm::{Format, WlShm};
use wayland_client::QueueHandle;

use crate::damage::Rect;
use crate::wayland::{BufferUData, State};

/// A wl_shm buffer with its mmap'd memory. Released buffers are recycled by the layer.
pub struct ShmBuffer {
    pub buffer: WlBuffer,
    pub width: i32,
    pub height: i32,
    pub stride: i32,
    pub ptr: *mut u8,
    pub len: usize,
    pub free: Arc<AtomicBool>,
    _file: File,
}

impl ShmBuffer {
    pub fn is_free(&self) -> bool {
        self.free.load(Ordering::Acquire)
    }

    pub fn mark_busy(&self) {
        self.free.store(false, Ordering::Release);
    }

    /// Copies RGBA/BGRA bytes into the buffer.
    pub fn write_bytes(&mut self, data: &[u8]) {
        let n = data.len().min(self.len);
        unsafe {
            ptr::copy_nonoverlapping(data.as_ptr(), self.ptr, n);
        }
    }

    /// Copies XRGB u32 pixels into the buffer in native little-endian order.
    pub fn write_pixels(&mut self, pixels: &[u32]) {
        let bytes = unsafe { std::slice::from_raw_parts(pixels.as_ptr() as *const u8, pixels.len() * 4) };
        self.write_bytes(bytes);
    }

    /// Direct mutable view of the mmap'd buffer as u32 pixels.
    pub fn pixels_mut(&mut self) -> &mut [u32] {
        unsafe { std::slice::from_raw_parts_mut(self.ptr as *mut u32, self.len / 4) }
    }
}

impl Drop for ShmBuffer {
    fn drop(&mut self) {
        self.buffer.destroy();
        unsafe {
            libc::munmap(self.ptr as *mut libc::c_void, self.len);
        }
    }
}

/// Creates a memfd-backed wl_shm buffer of `width x height` pixels.
pub fn create_buffer(
    shm: &WlShm,
    qh: &QueueHandle<State>,
    width: i32,
    height: i32,
    format: Format,
) -> Result<ShmBuffer, String> {
    let whole = Rect { x: 0, y: 0, w: width.max(0) as usize, h: height.max(0) as usize };
    create_view_buffer(shm, qh, width, height, whole, format)
}

/// Like `create_buffer`, but the wl_buffer shows only `view` of the `width x height` memory.
pub fn create_view_buffer(
    shm: &WlShm,
    qh: &QueueHandle<State>,
    width: i32,
    height: i32,
    view: Rect,
    format: Format,
) -> Result<ShmBuffer, String> {
    if view.x + view.w > width.max(0) as usize || view.y + view.h > height.max(0) as usize {
        return Err(format!("buffer view {view:?} outside {width}x{height}"));
    }
    if width <= 0 || height <= 0 {
        return Err(format!("invalid buffer size {width}x{height}"));
    }
    let stride = width * 4;
    let len = (stride as i64 * height as i64) as usize;
    let name = CString::new("tokiwa-shm").unwrap();
    let fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(format!("memfd_create: {}", std::io::Error::last_os_error()));
    }
    if unsafe { libc::ftruncate(fd, len as libc::off_t) } < 0 {
        let e = std::io::Error::last_os_error();
        unsafe { libc::close(fd) };
        return Err(format!("ftruncate: {e}"));
    }
    let ptr = unsafe { libc::mmap(ptr::null_mut(), len, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, fd, 0) };
    if ptr == libc::MAP_FAILED {
        let e = std::io::Error::last_os_error();
        unsafe { libc::close(fd) };
        return Err(format!("mmap: {e}"));
    }
    let file = unsafe { File::from_raw_fd(fd) };
    let pool = shm.create_pool(file.as_fd(), len as i32, qh, ());
    let free = Arc::new(AtomicBool::new(true));
    let offset = view.y as i32 * stride + view.x as i32 * 4;
    // clone: the proxy's user data and ShmBuffer share the release flag.
    let user_data = BufferUData { free: free.clone() };
    let buffer = pool.create_buffer(offset, view.w as i32, view.h as i32, stride, format, qh, user_data);
    pool.destroy();
    Ok(ShmBuffer { buffer, width, height, stride, ptr: ptr as *mut u8, len, free, _file: file })
}
