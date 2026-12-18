use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
#[repr(C)]
struct Dcb {
    length: u32,
    baud: u32,
    flags: u32,
    reserved: u16,
    xon_limit: u16,
    xoff_limit: u16,
    byte_size: u8,
    parity: u8,
    stop_bits: u8,
    xon: i8,
    xoff: i8,
    error: i8,
    eof: i8,
    event: i8,
    reserved1: u16,
}
#[repr(C)]
struct Timeouts {
    interval: u32,
    read_multiplier: u32,
    read_constant: u32,
    write_multiplier: u32,
    write_constant: u32,
}
#[link(name = "kernel32")]
extern "system" {
    fn GetCommState(handle: *mut c_void, dcb: *mut Dcb) -> i32;
    fn SetCommState(handle: *mut c_void, dcb: *const Dcb) -> i32;
    fn SetCommTimeouts(handle: *mut c_void, timeouts: *const Timeouts) -> i32;
    fn PurgeComm(handle: *mut c_void, flags: u32) -> i32;
    fn SetupComm(handle: *mut c_void, input: u32, output: u32) -> i32;
}
fn check(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
pub fn open(port: &str) -> io::Result<File> {
    if !port.starts_with("COM") || !port[3..].chars().all(|c| c.is_ascii_digit()) || port.len() == 3
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected COM port",
        ));
    }
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(0)
        .open(format!("\\\\.\\{port}"))?;
    // SAFETY: the open File owns a valid Win32 handle; the C-compatible structs
    // have documented DCB/COMMTIMEOUTS layout and live through all synchronous calls.
    unsafe {
        let mut dcb: Dcb = std::mem::zeroed();
        dcb.length = std::mem::size_of::<Dcb>() as u32;
        check(GetCommState(f.as_raw_handle(), &mut dcb))?;
        dcb.baud = 115200;
        dcb.flags = 1;
        dcb.byte_size = 8;
        dcb.parity = 0;
        dcb.stop_bits = 0;
        check(SetCommState(f.as_raw_handle(), &dcb))?;
        check(SetupComm(f.as_raw_handle(), 8192, 8192))?;
        check(SetCommTimeouts(
            f.as_raw_handle(),
            &Timeouts {
                interval: 50,
                read_multiplier: 0,
                read_constant: 5000,
                write_multiplier: 0,
                write_constant: 5000,
            },
        ))?;
        check(PurgeComm(f.as_raw_handle(), 12))?;
    }
    Ok(f)
}
