//! Safe bindings to the shared Windows/Linux SI104 USB SDK (native ABI 1.x).
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::fmt;
use std::ptr::NonNull;

pub const ALL_INTERFACES: u32 = 31;
pub const SPI_ONLY: u32 = 16;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct SpiConfig {
    pub data_bits: u32,
    pub sclk_hz: u32,
    pub timeout_ms: u32,
    pub role: u8,
    pub cpol: u8,
    pub cpha: u8,
    pub lsb_first: u8,
    pub io_mode: u8,
    pub prefer_dma: u8,
    pub cs_active_high: u8,
    pub reserved: u8,
}
impl Default for SpiConfig {
    fn default() -> Self {
        Self {
            data_bits: 8,
            sclk_hz: 1_000_000,
            timeout_ms: 1000,
            role: 0,
            cpol: 0,
            cpha: 0,
            lsb_first: 0,
            io_mode: 0,
            prefer_dma: 1,
            cs_active_high: 0,
            reserved: 0,
        }
    }
}
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct I2cConfig {
    pub bus_hz: u32,
    pub slave_addr: u16,
    pub timeout_ms: u16,
    pub role: u8,
    pub mode: u8,
    pub addr_10bit: u8,
    pub slave_mode: u8,
    pub reg_addr_16bit: u8,
    pub data_16bit: u8,
    pub data_big_endian: u8,
    pub reserved: u8,
}
impl Default for I2cConfig {
    fn default() -> Self {
        Self {
            bus_hz: 100_000,
            slave_addr: 0x30,
            timeout_ms: 1000,
            role: 0,
            mode: 0,
            addr_10bit: 0,
            slave_mode: 0,
            reg_addr_16bit: 0,
            data_16bit: 0,
            data_big_endian: 0,
            reserved: 0,
        }
    }
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct VccInfo {
    pub adc_mv: u32,
    pub threshold_mv: u32,
    pub adc_valid: u32,
    pub output_enabled: u32,
}
#[derive(Debug, Clone)]
pub struct Error {
    pub code: i32,
    pub backend_code: i32,
    pub firmware_status: u16,
    pub completion_unknown: bool,
    pub message: String,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (code={})", self.message, self.code)
    }
}
impl std::error::Error for Error {}
fn invalid(message: &str) -> Error {
    Error {
        code: -1,
        backend_code: 0,
        firmware_status: 0,
        completion_unknown: false,
        message: message.to_owned(),
    }
}
type Result<T> = std::result::Result<T, Error>;
#[repr(C)]
struct NativeError {
    code: i32,
    backend_code: i32,
    firmware_status: u16,
    completion_unknown: u8,
    reserved: u8,
    message: [c_char; 256],
}
#[repr(C)]
#[derive(Clone, Copy)]
struct NativeUsbInfo {
    vid: u16,
    pid: u16,
    bus: u8,
    address: u8,
    serial: [c_char; 64],
}
#[repr(C)]
struct NativeInfo {
    model: u32,
    firmware_version: u32,
    uuid: [u8; 16],
    serial: [c_char; 40],
}
#[derive(Debug, Clone)]
pub struct UsbInfo {
    pub vid: u16,
    pub pid: u16,
    pub bus: u8,
    pub address: u8,
    pub serial: String,
}
#[derive(Debug, Clone)]
pub struct Info {
    pub model: u32,
    pub firmware_version: u32,
    pub uuid: [u8; 16],
    pub serial: String,
}

extern "C" {
    fn si104_abi_version() -> u32;
    fn si104_last_error() -> *const NativeError;
    fn si104_enumerate(items: *mut NativeUsbInfo, capacity: usize, count: *mut usize) -> c_int;
    fn si104_open(
        serial: *const c_char,
        interfaces: u32,
        timeout: u32,
        out: *mut *mut c_void,
    ) -> c_int;
    fn si104_close(device: *mut c_void);
    fn si104_set_usb_timeout(device: *mut c_void, timeout: u32) -> c_int;
    fn si104_get_info(device: *mut c_void, interface: u32, info: *mut NativeInfo) -> c_int;
    fn si104_request(
        device: *mut c_void,
        interface: u32,
        cmd: u8,
        payload: *const u8,
        payload_size: u32,
        reply: *mut u8,
        reply_size: *mut u32,
    ) -> c_int;
    fn si104_spi_configure(device: *mut c_void, config: *const SpiConfig) -> c_int;
    fn si104_spi_transfer(
        device: *mut c_void,
        tx: *const u8,
        tx_size: u32,
        rx: *mut u8,
        rx_size: u32,
        flags: u32,
    ) -> c_int;
    fn si104_spi_tx_words(device: *mut c_void, words: *const u32, count: u32, flags: u32) -> c_int;
    fn si104_i2c_configure(device: *mut c_void, channel: u32, config: *const I2cConfig) -> c_int;
    fn si104_i2c_transfer(
        device: *mut c_void,
        channel: u32,
        address: u32,
        tx: *const u8,
        tx_size: u32,
        rx: *mut u8,
        rx_size: u32,
        monitor: u32,
        vcc: *mut VccInfo,
    ) -> c_int;
    fn si104_i2c_read_buffer(
        device: *mut c_void,
        channel: u32,
        command: u8,
        offset: u32,
        data: *mut u8,
        size: *mut u32,
    ) -> c_int;
    fn si104_i2c_write_buffer(
        device: *mut c_void,
        channel: u32,
        command: u8,
        offset: u32,
        data: *const u8,
        size: u32,
    ) -> c_int;
}
fn check(code: c_int) -> Result<()> {
    if code == 0 {
        return Ok(());
    }
    // Native error is thread-local, NUL-terminated, and copied before any new SDK call.
    let e = unsafe { &*si104_last_error() };
    Err(Error {
        code: e.code,
        backend_code: e.backend_code,
        firmware_status: e.firmware_status,
        completion_unknown: e.completion_unknown != 0,
        message: unsafe { CStr::from_ptr(e.message.as_ptr()) }
            .to_string_lossy()
            .into_owned(),
    })
}
fn abi() -> Result<()> {
    if unsafe { si104_abi_version() } >> 16 != 1 {
        Err(invalid("native SDK ABI must be 1.x"))
    } else {
        Ok(())
    }
}
fn size32(size: usize) -> Result<u32> {
    u32::try_from(size).map_err(|_| invalid("buffer too large"))
}

pub struct Device {
    handle: NonNull<c_void>,
}
// The native core serializes complete operations with its per-device mutex.
// Rust ownership ensures Drop cannot race a live reference to this Device.
unsafe impl Send for Device {}
unsafe impl Sync for Device {}
impl Drop for Device {
    fn drop(&mut self) {
        unsafe { si104_close(self.handle.as_ptr()) };
    }
}
impl Device {
    pub fn enumerate() -> Result<Vec<UsbInfo>> {
        abi()?;
        let mut count = 0;
        let rc = unsafe { si104_enumerate(std::ptr::null_mut(), 0, &mut count) };
        if rc != -9 {
            check(rc)?;
        }
        for _ in 0..3 {
            let empty = NativeUsbInfo {
                vid: 0,
                pid: 0,
                bus: 0,
                address: 0,
                serial: [0; 64],
            };
            let mut items = vec![empty; count];
            let rc = unsafe { si104_enumerate(items.as_mut_ptr(), items.len(), &mut count) };
            if rc == -9 {
                continue;
            }
            check(rc)?;
            items.truncate(count);
            return Ok(items
                .into_iter()
                .map(|d| UsbInfo {
                    vid: d.vid,
                    pid: d.pid,
                    bus: d.bus,
                    address: d.address,
                    serial: unsafe { CStr::from_ptr(d.serial.as_ptr()) }
                        .to_string_lossy()
                        .into_owned(),
                })
                .collect());
        }
        Err(invalid("USB device list keeps changing"))
    }
    pub fn open(serial: Option<&str>, interfaces: u32, usb_timeout_ms: u32) -> Result<Self> {
        abi()?;
        let serial = serial
            .map(CString::new)
            .transpose()
            .map_err(|_| invalid("serial contains NUL"))?;
        let mut handle = std::ptr::null_mut();
        check(unsafe {
            si104_open(
                serial.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
                interfaces,
                usb_timeout_ms,
                &mut handle,
            )
        })?;
        Ok(Self {
            handle: NonNull::new(handle)
                .ok_or_else(|| invalid("native SDK returned a null handle"))?,
        })
    }
    pub fn set_usb_timeout(&self, ms: u32) -> Result<()> {
        check(unsafe { si104_set_usb_timeout(self.handle.as_ptr(), ms) })
    }
    pub fn info(&self, interface: u32) -> Result<Info> {
        let mut value = NativeInfo {
            model: 0,
            firmware_version: 0,
            uuid: [0; 16],
            serial: [0; 40],
        };
        check(unsafe { si104_get_info(self.handle.as_ptr(), interface, &mut value) })?;
        Ok(Info {
            model: value.model,
            firmware_version: value.firmware_version,
            uuid: value.uuid,
            serial: unsafe { CStr::from_ptr(value.serial.as_ptr()) }
                .to_string_lossy()
                .into_owned(),
        })
    }
    pub fn request(&self, interface: u32, command: u8, payload: &[u8]) -> Result<Vec<u8>> {
        let mut reply = vec![0; 512];
        let mut size = 512;
        check(unsafe {
            si104_request(
                self.handle.as_ptr(),
                interface,
                command,
                payload.as_ptr(),
                size32(payload.len())?,
                reply.as_mut_ptr(),
                &mut size,
            )
        })?;
        reply.truncate(size as usize);
        Ok(reply)
    }
    pub fn ping(&self, interface: u32) -> Result<Vec<u8>> {
        self.request(interface, 1, &[])
    }
    pub fn version(&self, interface: u32) -> Result<Vec<u8>> {
        self.request(interface, 2, &[])
    }
    pub fn status(&self, interface: u32) -> Result<Vec<u8>> {
        self.request(interface, 3, &[])
    }
    pub fn runtime(&self, interface: u32) -> Result<Vec<u8>> {
        self.request(interface, 4, &[])
    }
    pub fn capabilities(&self, interface: u32) -> Result<Vec<u8>> {
        self.request(interface, 6, &[])
    }
    pub fn limits(&self, interface: u32) -> Result<Vec<u8>> {
        self.request(interface, 7, &[])
    }
    pub fn spi_configure(&self, config: &SpiConfig) -> Result<()> {
        check(unsafe { si104_spi_configure(self.handle.as_ptr(), config) })
    }
    pub fn spi_transfer(&self, tx: &[u8], rx_size: u32, flags: u32) -> Result<Vec<u8>> {
        if rx_size > 512 {
            return Err(invalid("SPI RX exceeds 512 bytes"));
        }
        let mut rx = vec![0; rx_size as usize];
        check(unsafe {
            si104_spi_transfer(
                self.handle.as_ptr(),
                tx.as_ptr(),
                size32(tx.len())?,
                rx.as_mut_ptr(),
                rx_size,
                flags,
            )
        })?;
        Ok(rx)
    }
    pub fn spi_tx_words(&self, words: &[u32], flags: u32) -> Result<()> {
        check(unsafe {
            si104_spi_tx_words(
                self.handle.as_ptr(),
                words.as_ptr(),
                size32(words.len())?,
                flags,
            )
        })
    }
    pub fn spi_abort(&self) -> Result<()> {
        self.request(4, 0x22, &[]).map(|_| ())
    }
    pub fn spi_tx_status(&self) -> Result<Vec<u8>> {
        self.request(4, 0x26, &[])
    }
    pub fn i2c_configure(&self, channel: u32, config: &I2cConfig) -> Result<()> {
        check(unsafe { si104_i2c_configure(self.handle.as_ptr(), channel, config) })
    }
    pub fn i2c_transfer(
        &self,
        channel: u32,
        address: u32,
        tx: &[u8],
        rx_size: u32,
        monitor_vcc: bool,
    ) -> Result<(Vec<u8>, Option<VccInfo>)> {
        if rx_size > 512 {
            return Err(invalid("I2C RX exceeds 512 bytes"));
        }
        let mut rx = vec![0; rx_size as usize];
        let mut vcc = VccInfo::default();
        check(unsafe {
            si104_i2c_transfer(
                self.handle.as_ptr(),
                channel,
                address,
                tx.as_ptr(),
                size32(tx.len())?,
                rx.as_mut_ptr(),
                rx_size,
                u32::from(monitor_vcc),
                &mut vcc,
            )
        })?;
        Ok((rx, if monitor_vcc { Some(vcc) } else { None }))
    }
    pub fn i2c_read_buffer(
        &self,
        channel: u32,
        command: u8,
        size: u32,
        offset: u32,
    ) -> Result<Vec<u8>> {
        if size > 512 {
            return Err(invalid("I2C RX exceeds 512 bytes"));
        }
        let mut data = vec![0; size as usize];
        let mut actual = size;
        check(unsafe {
            si104_i2c_read_buffer(
                self.handle.as_ptr(),
                channel,
                command,
                offset,
                data.as_mut_ptr(),
                &mut actual,
            )
        })?;
        data.truncate(actual as usize);
        Ok(data)
    }
    pub fn i2c_write_buffer(
        &self,
        channel: u32,
        command: u8,
        data: &[u8],
        offset: u32,
    ) -> Result<()> {
        check(unsafe {
            si104_i2c_write_buffer(
                self.handle.as_ptr(),
                channel,
                command,
                offset,
                data.as_ptr(),
                size32(data.len())?,
            )
        })
    }
    pub fn i2c_slave_read(&self, ch: u32, size: u32) -> Result<Vec<u8>> {
        self.i2c_read_buffer(ch, 0x12, size, 0)
    }
    pub fn i2c_slave_write(&self, ch: u32, data: &[u8]) -> Result<()> {
        self.i2c_write_buffer(ch, 0x13, data, 0)
    }
    pub fn i2c_mailbox_pop(&self, ch: u32, size: u32) -> Result<Vec<u8>> {
        self.i2c_read_buffer(ch, 0x17, size, 0)
    }
    pub fn i2c_mailbox_push(&self, ch: u32, data: &[u8]) -> Result<()> {
        self.i2c_write_buffer(ch, 0x16, data, 0)
    }
    pub fn i2c_reg_read(&self, ch: u32, offset: u32, size: u32) -> Result<Vec<u8>> {
        self.i2c_read_buffer(ch, 0x19, size, offset)
    }
    pub fn i2c_reg_write(&self, ch: u32, offset: u32, data: &[u8]) -> Result<()> {
        self.i2c_write_buffer(ch, 0x18, data, offset)
    }
    pub fn i2c_reg_reply(&self, ch: u32, offset: u32, size: u32) -> Result<Vec<u8>> {
        self.i2c_read_buffer(ch, 0x1a, size, offset)
    }
    pub fn i2c_abort(&self, ch: u32) -> Result<()> {
        self.request(ch, 0x14, &[]).map(|_| ())
    }
    pub fn i2c_reset(&self, ch: u32) -> Result<()> {
        self.request(ch, 0x15, &[]).map(|_| ())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn abi_layout_and_version() {
        assert_eq!(std::mem::size_of::<SpiConfig>(), 20);
        assert_eq!(std::mem::size_of::<I2cConfig>(), 16);
        assert_eq!(std::mem::size_of::<NativeInfo>(), 64);
        assert_eq!(std::mem::size_of::<NativeUsbInfo>(), 70);
        assert_eq!(std::mem::size_of::<NativeError>(), 268);
        abi().unwrap();
    }
    #[test]
    fn invalid_open_is_rejected_without_usb() {
        let e = Device::open(None, 0, 3000).err().unwrap();
        assert_eq!(e.code, -1);
        assert!(!e.completion_unknown);
        assert!(Device::open(Some("bad\0serial"), 16, 3000).is_err());
    }
}
