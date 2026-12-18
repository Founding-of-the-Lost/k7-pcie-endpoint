//! PCIe transport for the MCP1/ABI1 mailbox exposed by the mcpubar.sys driver (\\.\McpuBar0).
//! Converts each 24-byte MCN8 request frame into the mailbox register sequence and rebuilds the
//! exact 160-byte reply the UART framing layer produces (snapshot with bytes 4..6 = seq, op,
//! status, followed by the CRC16), so the harness's golden-model comparison applies unchanged.
//! Frames the UART framing layer itself rejects (bad CRC / version) never reach the engine and
//! have no mailbox equivalent: exchange() returns None for them.
use std::ffi::c_void;
use std::io;

const IOCTL_READ32: u32 = 0x8337_6000; // CTL_CODE(0x8337, 0x800, METHOD_BUFFERED, FILE_READ_DATA)
const IOCTL_WRITE32: u32 = 0x8337_e004; // CTL_CODE(0x8337, 0x801, METHOD_BUFFERED, FILE_READ_DATA|FILE_WRITE_DATA)
const MAGIC: u32 = 0x3150_434d; // "MCP1"

#[link(name = "kernel32")]
extern "system" {
    fn CreateFileW(name: *const u16, access: u32, share: u32, sa: *mut c_void, disp: u32, flags: u32, template: *mut c_void) -> *mut c_void;
    fn DeviceIoControl(h: *mut c_void, code: u32, inb: *const c_void, inn: u32, outb: *mut c_void, outn: u32, ret: *mut u32, ov: *mut c_void) -> i32;
    fn CloseHandle(h: *mut c_void) -> i32;
}

pub struct Pcie {
    h: *mut c_void,
    swap: bool,
}

impl Drop for Pcie {
    fn drop(&mut self) {
        // SAFETY: h is a handle returned by CreateFileW and closed exactly once.
        unsafe { CloseHandle(self.h) };
    }
}

fn crc16(data: &[u8]) -> u16 {
    let mut c = 0xffffu16;
    for &b in data {
        c ^= (b as u16) << 8;
        for _ in 0..8 {
            c = if c & 0x8000 != 0 { (c << 1) ^ 0x1021 } else { c << 1 };
        }
    }
    c
}

impl Pcie {
    pub fn open() -> io::Result<Self> {
        let name: Vec<u16> = "\\\\.\\McpuBar0\0".encode_utf16().collect();
        // SAFETY: name is NUL-terminated UTF-16; no security attributes or template.
        let h = unsafe { CreateFileW(name.as_ptr(), 0xC000_0000, 0, std::ptr::null_mut(), 3, 0, std::ptr::null_mut()) };
        if h as isize == -1 {
            return Err(io::Error::last_os_error());
        }
        let mut p = Pcie { h, swap: false };
        let m = p.r32(0)?;
        if m == MAGIC.swap_bytes() {
            p.swap = true;
        } else if m != MAGIC {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("not an MCP1 mailbox: {m:#x}")));
        }
        if p.r32(4)? != 1 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "mailbox ABI is not 1"));
        }
        Ok(p)
    }

    pub fn rd(&mut self, off: u32, out: &mut [u32]) -> io::Result<()> {
        let req = [off, out.len() as u32];
        let mut got = 0u32;
        // SAFETY: buffers are valid for the given sizes for the duration of the synchronous call.
        let ok = unsafe {
            DeviceIoControl(self.h, IOCTL_READ32, req.as_ptr() as *const c_void, 8, out.as_mut_ptr() as *mut c_void, (out.len() * 4) as u32, &mut got, std::ptr::null_mut())
        };
        if ok == 0 || got as usize != out.len() * 4 {
            return Err(io::Error::last_os_error());
        }
        if self.swap {
            for v in out.iter_mut() {
                *v = v.swap_bytes();
            }
        }
        Ok(())
    }
    /// v35 driver: read with WIDTH-byte CPU loads (4/8/16/32) inside 0x600-0xFFF. The driver refuses
    /// (not supported) unless the card reports multi-DWORD read support.
    pub fn rd_wide(&mut self, off: u32, out: &mut [u32], width: u32) -> io::Result<()> {
        const IOCTL_READWIDE: u32 = 0x8337_600c; // CTL_CODE(0x8337, 0x803, METHOD_BUFFERED, FILE_READ_DATA)
        let req = [off, out.len() as u32, width];
        let mut got = 0u32;
        // SAFETY: buffers are valid for the given sizes for the duration of the synchronous call.
        let ok = unsafe {
            DeviceIoControl(self.h, IOCTL_READWIDE, req.as_ptr() as *const c_void, 12, out.as_mut_ptr() as *mut c_void, (out.len() * 4) as u32, &mut got, std::ptr::null_mut())
        };
        if ok == 0 || got as usize != out.len() * 4 {
            return Err(io::Error::last_os_error());
        }
        if self.swap {
            for v in out.iter_mut() {
                *v = v.swap_bytes();
            }
        }
        Ok(())
    }
    /// v36 driver: DMA buffer state. Returns (bus address, size, armed, card status 0x44c, card ops 0x450, setup NTSTATUS).
    pub fn dma_info(&mut self) -> io::Result<(u64, u32, bool, u32, u32, u32, u32)> {
        const IOCTL_DMA_INFO: u32 = 0x8337_6010; // CTL_CODE(0x8337, 0x804, METHOD_BUFFERED, FILE_READ_DATA)
        let mut o = [0u32; 8];
        let mut got = 0u32;
        // SAFETY: output buffer valid for 32 bytes during the synchronous call.
        let ok = unsafe { DeviceIoControl(self.h, IOCTL_DMA_INFO, std::ptr::null(), 0, o.as_mut_ptr() as *mut c_void, 32, &mut got, std::ptr::null_mut()) };
        if ok == 0 || got < 32 {
            return Err(io::Error::last_os_error());
        }
        // o[6]: driver 1.2.1+ reports its PCI interface query status there (1.2.0 reported the swap flag).
        Ok(((o[0] as u64) | ((o[1] as u64) << 32), o[2], o[3] != 0, o[4], o[5], o[7], o[6]))
    }
    /// v36 driver: copy bytes [off, off+out.len()*4) of the DMA buffer (raw, as the card wrote them).
    pub fn dma_copy(&mut self, off: u32, out: &mut [u32]) -> io::Result<()> {
        const IOCTL_DMA_COPY: u32 = 0x8337_6016; // CTL_CODE(0x8337, 0x805, METHOD_OUT_DIRECT, FILE_READ_DATA)
        let req = [off, (out.len() * 4) as u32];
        let mut got = 0u32;
        // SAFETY: buffers are valid for the given sizes for the duration of the synchronous call.
        let ok = unsafe { DeviceIoControl(self.h, IOCTL_DMA_COPY, req.as_ptr() as *const c_void, 8, out.as_mut_ptr() as *mut c_void, (out.len() * 4) as u32, &mut got, std::ptr::null_mut()) };
        if ok == 0 || got as usize != out.len() * 4 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    /// v36 driver: COUNT raw list entries, then COUNT 16-word lines (in list order), from the DMA buffer.
    pub fn dma_dirty(&mut self, count: u32, out: &mut [u32]) -> io::Result<()> {
        const IOCTL_DMA_DIRTY: u32 = 0x8337_601a; // CTL_CODE(0x8337, 0x806, METHOD_OUT_DIRECT, FILE_READ_DATA)
        let n = count as usize * 17;
        assert!(out.len() >= n);
        let req = [count];
        let mut got = 0u32;
        // SAFETY: buffers are valid for the given sizes for the duration of the synchronous call.
        let ok = unsafe { DeviceIoControl(self.h, IOCTL_DMA_DIRTY, req.as_ptr() as *const c_void, 4, out.as_mut_ptr() as *mut c_void, (n * 4) as u32, &mut got, std::ptr::null_mut()) };
        if ok == 0 || got as usize != n * 4 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    pub fn swapped(&self) -> bool {
        self.swap
    }
    pub fn r32(&mut self, off: u32) -> io::Result<u32> {
        let mut v = [0u32];
        self.rd(off, &mut v)?;
        Ok(v[0])
    }
    pub fn wr(&mut self, off: u32, vals: &[u32]) -> io::Result<()> {
        let mut buf = vec![off, vals.len() as u32];
        buf.extend(vals.iter().map(|&v| if self.swap { v.swap_bytes() } else { v }));
        let mut got = 0u32;
        // SAFETY: buf is valid for its byte length during the synchronous call; no output buffer.
        let ok = unsafe {
            DeviceIoControl(self.h, IOCTL_WRITE32, buf.as_ptr() as *const c_void, (buf.len() * 4) as u32, std::ptr::null_mut(), 0, &mut got, std::ptr::null_mut())
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// One command through the mailbox. None = frame rejected by the UART framing layer (no mailbox equivalent).
    pub fn exchange(&mut self, p: &[u8; 24]) -> io::Result<Option<[u8; 160]>> {
        if p[0] != 0xa5 || p[1] != 0x5a || p[2] != 10 || crc16(&p[2..22]) != u16::from_le_bytes([p[22], p[23]]) {
            return Ok(None);
        }
        let (op, seq, flags) = (p[3] as u32, p[4] as u32, p[5] as u32);
        let mut args = [0u32; 4];
        for (i, a) in args.iter_mut().enumerate() {
            *a = u32::from_le_bytes([p[6 + 4 * i], p[7 + 4 * i], p[8 + 4 * i], p[9 + 4 * i]]);
        }
        let mut st = self.r32(8)?;
        let mut spins = 0u32;
        while st & 3 != 0 || st & 4 == 0 {
            spins += 1;
            if spins > 10_000_000 {
                return Err(io::Error::new(io::ErrorKind::TimedOut, format!("mailbox never idle: {st:#x}")));
            }
            st = self.r32(8)?;
        }
        self.wr(0x20, &[op | (flags << 8), args[0], args[1], args[2], args[3]])?;
        self.r32(8)?; // order the staged writes before the doorbell
        self.wr(0x34, &[seq])?;
        let mut polls = 0u64;
        loop {
            if self.r32(8)? & 2 != 0 {
                break;
            }
            polls += 1;
            if polls > 50_000_000 {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "engine never completed"));
            }
        }
        if self.r32(0x0c)? != seq {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "sequence mismatch"));
        }
        let status = self.r32(0x10)? & 0xff;
        let mut words = [0u32; 40];
        self.rd(0x100, &mut words)?;
        let mut q = [0u8; 160];
        for (i, w) in words.iter().enumerate() {
            for b in 0..4 {
                if 4 * i + b < 158 {
                    q[4 * i + b] = (w >> (8 * b)) as u8;
                }
            }
        }
        if &q[..4] != b"MCN8" || q[7] != 10 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "snapshot is not MCN8/ABI10"));
        }
        q[4] = seq as u8;
        q[5] = op as u8;
        q[6] = status as u8;
        let c = crc16(&q[..158]);
        q[158] = c as u8;
        q[159] = (c >> 8) as u8;
        self.wr(0x38, &[seq])?;
        if self.r32(8)? & 2 != 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "acknowledge ignored"));
        }
        Ok(Some(q))
    }
}
