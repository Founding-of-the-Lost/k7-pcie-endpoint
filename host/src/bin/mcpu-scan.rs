//! MCPU change-scan tools for the SCN1 block (v34 image): a 256 KiB on-card buffer written by an
//! on-card producer (or the host), where the MCPU compares every write with the stored word and
//! keeps a list of the 64-byte lines whose value actually changed.
//!
//! The host's job in every mode is the same: keep a mirror of the card buffer exactly up to date.
//!   filter OFF: read the whole buffer and compare (what software must do without change tracking)
//!   filter ON : ask the MCPU which lines changed, read only those, then clear the list
//! A software model of the card (same xorshift32 producer) checks the hardware and both mirrors.
//!
//!   mcpu-scan test                     correctness gate (exact dirty list, counters, mirrors)
//!   mcpu-scan bench OUT.jsonl [REPS]   filter ON vs OFF over a change-rate sweep
//!   mcpu-scan demo SECONDS on|off K HZ keep the mirror in sync HZ times/s with K writes per frame
//! Needs Administrator (device ACL) and the v34 image.

const WORDS: usize = 65536;
const LINES: usize = 4096;
const WIN: usize = 512;

fn xs(v: u32) -> u32 {
    let mut t = v ^ (v << 13);
    t ^= t >> 17;
    t ^ (t << 5)
}

/// Software model of the SCN1 block.
#[derive(Clone)]
struct Model {
    mem: Vec<u32>,
    dirty: Vec<bool>,
    list: Vec<u16>,
    x: u32,
    mask: u32,
    frames: u32,
    seen: u32,
    changed: u32,
}
impl Model {
    fn new() -> Self {
        Model { mem: vec![0; WORDS], dirty: vec![false; LINES], list: Vec::new(), x: 1, mask: !0, frames: 0, seen: 0, changed: 0 }
    }
    fn write(&mut self, a: usize, v: u32) {
        self.seen = self.seen.wrapping_add(1);
        if self.mem[a] != v {
            self.mem[a] = v;
            self.changed = self.changed.wrapping_add(1);
            let l = a >> 4;
            if !self.dirty[l] {
                self.dirty[l] = true;
                self.list.push(l as u16);
            }
        }
    }
    fn frame(&mut self, k: u32) {
        for _ in 0..k {
            let x1 = xs(self.x);
            let x2 = xs(x1);
            self.x = x2;
            let a = (x1 & 0xffff) as usize;
            let v = self.mem[a] ^ (x2 & self.mask);
            self.write(a, v);
        }
        if k > 0 {
            self.frames = self.frames.wrapping_add(1);
        }
    }
    fn clear(&mut self) {
        for &l in &self.list {
            self.dirty[l as usize] = false;
        }
        self.list.clear();
    }
    fn zero(&mut self) {
        self.mem.fill(0);
        self.dirty.fill(false);
        self.list.clear();
    }
}

#[cfg(windows)]
#[path = "../pcie.rs"]
#[allow(dead_code)] // the C11 mailbox exchange() is not used here
mod pcie;

#[cfg(windows)]
mod card {
    use super::*;
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThread() -> *mut c_void;
        fn GetThreadTimes(h: *mut c_void, c: *mut u64, e: *mut u64, k: *mut u64, u: *mut u64) -> i32;
    }
    /// CPU time (kernel + user) of the calling thread in microseconds. MMIO reads stall the core
    /// inside the driver, so they show up here (and in Task Manager) as kernel time.
    pub fn cpu_us() -> f64 {
        let (mut c, mut e, mut k, mut u) = (0, 0, 0, 0);
        // SAFETY: pseudo-handle of the current thread; four valid out pointers.
        unsafe { GetThreadTimes(GetCurrentThread(), &mut c, &mut e, &mut k, &mut u) };
        (k + u) as f64 / 10.0
    }
    pub struct Card {
        p: pcie::Pcie,
        pub words_read: u64,
        dma_seq: u32,
        dma_swap: Option<bool>,
        dbuf: Vec<u32>,
    }
    impl Card {
        pub fn open() -> Card {
            let p = pcie::Pcie::open().expect("open \\\\.\\McpuBar0 (run as Administrator; driver loaded?)");
            let mut c = Card { p, words_read: 0, dma_seq: 0, dma_swap: None, dbuf: vec![0u32; WORDS * 17 / 16 + 64] };
            let id = c.r(0x400);
            assert_eq!(id, 0x314e_4353, "no SCN1 change-scan block (got {id:#x}) - the v34 image is required");
            assert_eq!(c.r(0x404) & 0xffff_0000, 0x1004_0000, "unexpected SCN1 geometry");
            let w = width();
            assert!(w == 4 || c.multi_dw(), "--width {w} needs the v35 image (multi-DWORD reads); this card reports none");
            if dma() {
                assert!(c.r(0x404) & 4 != 0, "--dma needs the v36 image (card reports no DMA)");
                let (bus, size, armed, status, ops, setup, query) = c.p.dma_info().expect("DMA_INFO failed - is driver 1.2 (v36) installed?");
                eprintln!("DMA_INFO: armed {armed}, buffer {bus:#x}/{size:#x}, card status {status:#x} (bit2 = bus master on), setup {setup:#x}, PCI interface query {query:#x}");
                assert!(armed && size >= 0x45000, "driver did not arm DMA (size {size:#x}, setup status {setup:#x})");
                assert!(status & 4 != 0, "bus mastering is off (card status {status:#x})");
                assert!(status & 2 != 0, "card reports DMA disarmed (status {status:#x})");
                c.dma_seq = ops;
                eprintln!("DMA armed: buffer bus {bus:#x}, {size:#x} bytes, card ops {ops}, dropped bursts {}", status >> 16);
            }
            c
        }
        /// Wait for the sequence word of the operation just started. Spins (yielding) for up to 20 ms, then falls
        /// back to 1 ms sleeps. (v36-v39 slept after 50 us, which rounded every DMA up to the 1 ms timer tick.)
        fn dma_wait(&mut self) {
            let want = self.dma_seq;
            let t = std::time::Instant::now();
            let mut s = [0u32; 1];
            loop {
                self.p.dma_copy(0x44000, &mut s).expect("DMA_COPY seq");
                let raw = s[0];
                match self.dma_swap {
                    None if raw == want => { self.dma_swap = Some(false); return; }
                    None if raw.swap_bytes() == want => { self.dma_swap = Some(true); return; }
                    Some(false) if raw == want => return,
                    Some(true) if raw.swap_bytes() == want => return,
                    _ => {}
                }
                let el = t.elapsed();
                assert!(el.as_secs() < 2, "DMA sequence {want} never arrived (raw {raw:#x}); card status {:#x}", self.r(0x44c));
                if el.as_millis() > 20 {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                } else {
                    std::thread::yield_now();
                }
            }
        }
        fn dsw(&self, v: u32) -> u32 {
            if self.dma_swap == Some(true) { v.swap_bytes() } else { v }
        }
        /// v36 filter OFF: card DMAs the whole image into RAM, the CPU diffs it against the mirror.
        fn dma_full(&mut self, mirror: &mut [u32]) -> usize {
            self.w(0x420, 4);
            self.dma_seq = self.dma_seq.wrapping_add(1);
            self.dma_wait();
            let mut buf = std::mem::take(&mut self.dbuf);
            self.p.dma_copy(0, &mut buf[..WORDS]).expect("DMA_COPY image");
            self.words_read += WORDS as u64;
            let mut n = 0;
            for (a, &raw) in buf[..WORDS].iter().enumerate() {
                let v = self.dsw(raw);
                if mirror[a] != v {
                    mirror[a] = v;
                    n += 1;
                }
            }
            self.dbuf = buf;
            n
        }
        /// v36 filter ON: card DMAs the dirty list and only the dirty lines; the CPU applies those lines.
        fn dma_sync(&mut self, mirror: &mut [u32]) -> (usize, usize) {
            self.w(0x420, 5);
            self.dma_seq = self.dma_seq.wrapping_add(1);
            self.dma_wait();
            let count = self.r(0x410) as usize;
            let mut buf = std::mem::take(&mut self.dbuf);
            let mut n = 0;
            if count > 0 {
                self.p.dma_dirty(count as u32, &mut buf[..count * 17]).expect("DMA_DIRTY");
                self.words_read += (count * 17) as u64;
                for k in 0..count {
                    let line = (self.dsw(buf[k]) & 0xfff) as usize;
                    for j in 0..16 {
                        let v = self.dsw(buf[count + k * 16 + j]);
                        let a = line * 16 + j;
                        if mirror[a] != v {
                            mirror[a] = v;
                            n += 1;
                        }
                    }
                }
            }
            self.dbuf = buf;
            self.cmd(2);
            (count, n)
        }
        pub fn dma_dropped(&mut self) -> u32 {
            self.r(0x44c) >> 16
        }
        /// v35 capability: the card answers multi-DWORD reads (0x404 bit 1).
        pub fn multi_dw(&mut self) -> bool {
            self.r(0x404) & 2 != 0
        }
        /// Read with an explicit CPU load width (4/8/16/32 bytes), list/data windows only.
        pub fn rd_w(&mut self, o: u32, out: &mut [u32], w: u32) {
            if w == 4 {
                return self.rd(o, out);
            }
            self.p.rd_wide(o, out, w).unwrap_or_else(|e| panic!("wide read {o:#x} x{} w{w}: {e}", out.len()));
        }
        pub fn r(&mut self, o: u32) -> u32 {
            self.p.r32(o).unwrap_or_else(|e| panic!("read {o:#x}: {e}"))
        }
        pub fn w(&mut self, o: u32, v: u32) {
            self.p.wr(o, &[v]).unwrap_or_else(|e| panic!("write {o:#x}={v:#x}: {e}"))
        }
        fn rd(&mut self, o: u32, out: &mut [u32]) {
            self.p.rd(o, out).unwrap_or_else(|e| panic!("read {o:#x} x{}: {e}", out.len()));
        }
        pub fn idle(&mut self) {
            let mut n = 0u64;
            while self.r(0x404) & 1 != 0 {
                n += 1;
                assert!(n < 100_000_000, "SCN1 stuck busy");
            }
        }
        pub fn cmd(&mut self, c: u32) {
            self.w(0x420, c);
            self.idle();
        }
        pub fn frame(&mut self, k: u32) {
            self.w(0x414, k);
            self.cmd(1);
        }
        /// Model state for the counters/producer the card already holds (they survive restarts).
        pub fn adopt(&mut self, m: &mut Model) {
            m.frames = self.r(0x424);
            m.seen = self.r(0x428);
            m.changed = self.r(0x42c);
            m.x = self.r(0x418);
            m.mask = self.r(0x41c);
        }
        pub fn hw_list(&mut self) -> Vec<usize> {
            let count = self.r(0x410) as usize;
            let mut list = Vec::with_capacity(count);
            let mut buf = [0u32; 128];
            let mut base = 0;
            while base < count {
                let n = (count - base).min(128);
                self.w(0x40c, base as u32);
                let per = (width() / 4) as usize;
                let nr = ((n + per - 1) / per * per).min(128); // whole loads; extra entries are ignored
                let w = width();
                self.rd_w(0x600, &mut buf[..nr], w);
                list.extend(buf[..n].iter().map(|&v| v as usize));
                base += n;
            }
            list
        }
        /// Filter OFF: read every word and compare. Returns words that differed.
        pub fn full_scan(&mut self, mirror: &mut [u32]) -> usize {
            if dma() {
                return self.dma_full(mirror);
            }
            let mut buf = [0u32; WIN];
            let mut n = 0;
            for win in 0..WORDS / WIN {
                self.w(0x408, (win * WIN) as u32);
                let w = width();
                self.rd_w(0x800, &mut buf, w);
                self.words_read += WIN as u64;
                for (i, &v) in buf.iter().enumerate() {
                    let a = win * WIN + i;
                    if mirror[a] != v {
                        mirror[a] = v;
                        n += 1;
                    }
                }
            }
            n
        }
        /// Filter ON: read the dirty-line list, then only those lines (adjacent lines in one read),
        /// then clear the list. Returns (dirty lines, words that differed).
        pub fn mcpu_sync(&mut self, mirror: &mut [u32]) -> (usize, usize) {
            if dma() {
                return self.dma_sync(mirror);
            }
            let mut list = self.hw_list();
            list.sort_unstable();
            let mut n = 0;
            let mut cur = usize::MAX;
            let mut buf = [0u32; WIN];
            let mut i = 0;
            while i < list.len() {
                let (l0, win) = (list[i], list[i] / 32);
                let mut j = i + 1;
                while j < list.len() && list[j] == list[j - 1] + 1 && list[j] / 32 == win {
                    j += 1;
                }
                if win != cur {
                    self.w(0x408, (win * WIN) as u32);
                    cur = win;
                }
                let words = (j - i) * 16;
                let w = width();
                self.rd_w(0x800 + ((l0 % 32) * 64) as u32, &mut buf[..words], w);
                self.words_read += words as u64;
                for (k, &v) in buf[..words].iter().enumerate() {
                    let a = l0 * 16 + k;
                    if mirror[a] != v {
                        mirror[a] = v;
                        n += 1;
                    }
                }
                i = j;
            }
            self.cmd(2);
            (list.len(), n)
        }
        pub fn check_counters(&mut self, m: &Model, at: &str) {
            let hw = [self.r(0x410), self.r(0x418), self.r(0x424), self.r(0x428), self.r(0x42c)];
            let sw = [m.list.len() as u32, m.x, m.frames, m.seen, m.changed];
            assert_eq!(hw, sw, "{at}: hardware [count, x, frames, seen, changed] != model");
        }
    }
}

/// v36 hang hunt: DMA dirty syncs from the smallest to larger sizes, printing each step BEFORE it
/// runs, so a hang names the first size that triggers it. Stops at the first failure.
#[cfg(windows)]
fn dmaprobe() {
    use card::*;
    assert!(dma(), "dmaprobe needs --dma");
    let mut c = Card::open();
    let mut m = Model::new();
    c.idle();
    c.w(0x41c, !0);
    c.w(0x418, 0x2545_f491);
    c.cmd(3);
    c.adopt(&mut m);
    m.zero();
    let mut mirror = vec![0u32; WORDS];
    let mut n = 0;
    let mut stat = |c: &mut Card, at: &str| {
        n += 1;
        println!("step {n:>2} {at}: card status {:#x}, ops {}", c.r(0x44c), c.r(0x450));
    };
    for i in 0..3 {
        stat(&mut c, &format!("start: empty dirty sync #{i} (sequence word only)"));
        c.mcpu_sync(&mut mirror);
    }
    for k in [1u32, 2, 3, 4, 5, 6, 7, 8, 9, 15, 16, 17, 31, 32, 33, 64, 100, 300, 1000, 3000] {
        c.frame(k);
        m.frame(k);
        let lines = m.list.len();
        stat(&mut c, &format!("start: frame k={k} -> DMA dirty sync of {lines} lines"));
        let (got, _) = c.mcpu_sync(&mut mirror);
        m.clear();
        assert_eq!(got, lines, "k={k}: card listed {got} lines, model {lines}");
        assert!(mirror == m.mem, "k={k}: mirror != model buffer");
        println!("        ok k={k} ({lines} lines)");
    }
    stat(&mut c, "start: one DMA full readback");
    c.full_scan(&mut mirror);
    assert!(mirror == m.mem, "full readback: mirror != model buffer");
    stat(&mut c, "end");
    println!("DMA_PROBE_PASS dropped bursts {}", c.dma_dropped());
}

#[cfg(windows)]
fn test() {
    use card::*;
    let mut c = Card::open();
    let mut m = Model::new();
    c.idle();
    c.w(0x41c, !0);
    c.w(0x418, 0x2545_f491);
    c.cmd(3);
    c.adopt(&mut m);
    m.zero();
    let mut mirror = vec![0xdead_beefu32; WORDS];
    let mut gate = 0;
    let mut check = |c: &mut Card, m: &mut Model, mirror: &mut Vec<u32>, at: &str, full: bool| {
        c.check_counters(m, at);
        let hw: Vec<usize> = c.hw_list();
        let sw: Vec<usize> = m.list.iter().map(|&l| l as usize).collect();
        assert_eq!(hw, sw, "{at}: dirty list (order included) != model");
        if full {
            c.full_scan(mirror);
        } else {
            c.mcpu_sync(mirror);
            m.clear();
        }
        assert!(*mirror == m.mem, "{at}: mirror != model buffer");
        gate += 1;
        println!("ok {gate:>3} {at} (lines {})", sw.len());
    };
    check(&mut c, &mut m, &mut mirror, "zero + full readback", true);
    c.cmd(2);
    m.clear();
    for (k, mask) in [(1u32, !0u32), (7, !0), (100, !0), (3000, !0), (5000, 0), (50, 0x100), (200_000, !0), (64, 1)] {
        c.w(0x41c, mask);
        m.mask = mask;
        c.frame(k);
        m.frame(k);
        check(&mut c, &mut m, &mut mirror, &format!("frame k={k} mask={mask:#x} -> MCPU sync"), false);
        c.frame(k);
        m.frame(k);
        check(&mut c, &mut m, &mut mirror, &format!("frame k={k} mask={mask:#x} -> full scan"), true);
        c.cmd(2);
        m.clear();
        if mask == 0 {
            assert!(m.list.is_empty());
        }
    }
    // host writes through the data window, a third of them rewriting the same value
    for k in 0..300u32 {
        let w = xs(k.wrapping_mul(7919) + 1);
        let a = (w & 0xffff) as usize;
        let v = if k % 3 == 0 { m.mem[a] } else { w };
        c.w(0x408, (a & !(WIN - 1)) as u32);
        c.w(0x800 + ((a % WIN) * 4) as u32, v);
        m.write(a, v);
    }
    check(&mut c, &mut m, &mut mirror, "300 host writes (100 same-value) -> MCPU sync", false);
    c.cmd(3);
    m.zero();
    check(&mut c, &mut m, &mut mirror, "zero again + full readback", true);
    if dma() {
        let d = c.dma_dropped();
        assert_eq!(d, 0, "card dropped {d} DMA bursts at the fence");
        println!("DMA: no bursts dropped at the fence");
    }
    println!("SCAN_TEST_PASS checks={gate}{}", if dma() { " (DMA)" } else { "" });
}

#[cfg(windows)]
fn bench(out: &str, reps: usize) {
    use card::*;
    use std::io::Write;
    let mut f = std::fs::File::create(out).unwrap();
    let mut c = Card::open();
    let mut m = Model::new();
    c.idle();
    c.w(0x41c, !0);
    c.cmd(3);
    c.adopt(&mut m);
    m.zero();
    let mut mirror = vec![0u32; WORDS];
    // (label, writes per frame, value mask). mask 0 = the producer writes but never changes a value.
    let cases: Vec<(String, u32, u32)> = std::iter::once(("writes_no_change".to_string(), 5000u32, 0u32))
        .chain([0u32, 1, 4, 16, 64, 256, 1024, 4096, 16384, 65536, 262_144].iter().map(|&k| (format!("k{k}"), k, !0u32)))
        .collect();
    println!("{:<18} {:>7} | {:>7} {:>7} | {:>10} {:>10} | {:>9} {:>9} | {:>8} | {:>9} {:>9}", "case", "writes", "lines", "words", "read ON", "read OFF", "wall ON", "wall OFF", "speedup", "cpu ON", "cpu OFF");
    for (label, k, mask) in cases {
        c.w(0x41c, mask);
        m.mask = mask;
        let mut res: [Vec<(f64, f64, u64)>; 2] = [Vec::new(), Vec::new()];
        let (mut lines, mut words) = (0, 0);
        for rep in 0..2 * reps {
            let on = rep % 2 == 0;
            c.frame(k);
            m.frame(k);
            let clocks = c.r(0x430);
            let before = c.words_read;
            let (t, cpu) = (std::time::Instant::now(), cpu_us());
            let (l, n) = if on {
                c.mcpu_sync(&mut mirror)
            } else {
                let n = c.full_scan(&mut mirror);
                (m.list.len(), n)
            };
            let (wall, cpu) = (t.elapsed().as_secs_f64() * 1e6, cpu_us() - cpu);
            if !on {
                c.cmd(2); // keep the card's list consistent; not part of the filter-OFF cost
            }
            m.clear();
            let ok = mirror == m.mem;
            assert!(ok, "{label} rep {rep}: mirror != model");
            c.check_counters(&m, &label);
            let read = c.words_read - before;
            (lines, words) = (l, n);
            res[on as usize].push((wall, cpu, read));
            writeln!(f, "{{\"case\":\"{label}\",\"writes\":{k},\"mask\":{mask},\"filter\":\"{}\",\"rep\":{rep},\"dirty_lines\":{l},\"changed_words\":{n},\"words_read\":{read},\"wall_us\":{wall:.1},\"cpu_us\":{cpu:.1},\"frame_clocks\":{clocks},\"mirror_ok\":{ok}}}", if on { "on" } else { "off" }).unwrap();
        }
        let med = |v: &mut Vec<(f64, f64, u64)>, i: usize| {
            let mut x: Vec<f64> = v.iter().map(|r| if i == 0 { r.0 } else { r.1 }).collect();
            x.sort_by(f64::total_cmp);
            x[x.len() / 2]
        };
        let (won, woff) = (med(&mut res[1], 0), med(&mut res[0], 0));
        let (con, coff) = (med(&mut res[1], 1), med(&mut res[0], 1));
        println!("{label:<18} {k:>7} | {lines:>7} {words:>7} | {:>10} {:>10} | {:>7.0}us {:>7.0}us | {:>7.1}x | {:>7.0}us {:>7.0}us", res[1][0].2, res[0][0].2, won, woff, woff / won, con, coff);
    }
    println!("SCAN_BENCH_DONE all mirrors matched the model; rows in {out}");
}

#[cfg(windows)]
fn demo(secs: f64, on: bool, k: u32, hz: f64) {
    use card::*;
    let mut c = Card::open();
    let mut m = Model::new();
    c.idle();
    c.w(0x41c, !0);
    c.cmd(3);
    c.adopt(&mut m);
    m.zero();
    let mut mirror = vec![0u32; WORDS];
    println!("demo: filter {} - {k} producer writes per frame, target {hz} syncs/s, {secs} s. Watch Task Manager (CPU) now.", if on { "ON (MCPU tells the CPU what changed)" } else { "OFF (CPU scans the whole buffer)" });
    let start = std::time::Instant::now();
    let period = std::time::Duration::from_secs_f64(1.0 / hz);
    let mut next = start;
    let (mut syncs, mut sec_syncs, mut sec_cpu, mut sec_start, mut lat_sum) = (0u64, 0u64, cpu_us(), std::time::Instant::now(), 0.0);
    let mut late = 0u64;
    while start.elapsed().as_secs_f64() < secs {
        c.frame(k);
        m.frame(k);
        let t = std::time::Instant::now();
        if on {
            c.mcpu_sync(&mut mirror);
        } else {
            c.full_scan(&mut mirror);
            c.cmd(2);
        }
        lat_sum += t.elapsed().as_secs_f64() * 1e3;
        m.clear();
        assert!(mirror == m.mem, "mirror diverged from the model");
        syncs += 1;
        sec_syncs += 1;
        next += period;
        let now = std::time::Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        } else {
            late += 1;
            next = now;
        }
        if sec_start.elapsed().as_secs_f64() >= 1.0 {
            let el = sec_start.elapsed().as_secs_f64();
            let cpu = (cpu_us() - sec_cpu) / (el * 1e6) * 100.0;
            println!("{:>5.1}s  syncs/s {:>6.1}  sync {:>8.3} ms  CPU {:>5.1}% of one core  mirror exact", start.elapsed().as_secs_f64(), sec_syncs as f64 / el, lat_sum / sec_syncs as f64, cpu);
            (sec_syncs, sec_cpu, sec_start, lat_sum) = (0, cpu_us(), std::time::Instant::now(), 0.0);
        }
    }
    println!("DEMO_DONE syncs={syncs} missed_deadlines={late} mirror matched the model after every sync");
}

/// One fixed unit of background CPU work: a 64x64 Mandelbrot tile, 256 iterations max.
fn job_unit(seed: u64) -> u32 {
    let (ox, oy) = (-2.0 + (seed % 7) as f64 * 0.3, -1.2 + (seed % 5) as f64 * 0.3);
    let mut sum = 0u32;
    for py in 0..64 {
        for px in 0..64 {
            let (cx, cy) = (ox + px as f64 * 0.005, oy + py as f64 * 0.005);
            let (mut x, mut y, mut i) = (0.0f64, 0.0f64, 0u32);
            while i < 256 && x * x + y * y <= 4.0 {
                let t = x * x - y * y + cx;
                y = 2.0 * x * y + cy;
                x = t;
                i += 1;
            }
            sum = sum.wrapping_add(i);
        }
    }
    sum
}

/// GUI run: keep the mirror exact HZ times per second for SECONDS while a background job runs on
/// the SAME logical core, so every microsecond the sync costs is taken from the job.
/// Streams "STAT {json}" twice a second and a final "DONE {json}" line.
#[cfg(windows)]
fn gui_run(on: bool, secs: f64, k: u32, hz: f64, core: u32) {
    use card::*;
    use std::io::Write;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
    use std::sync::Arc;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThread() -> *mut std::ffi::c_void;
        fn SetThreadAffinityMask(h: *mut std::ffi::c_void, mask: usize) -> usize;
    }
    let pin = move || {
        // SAFETY: pseudo-handle of the calling thread; mask selects one existing logical core.
        let ok = unsafe { SetThreadAffinityMask(GetCurrentThread(), 1usize << core) };
        assert!(ok != 0, "could not pin to core {core}");
    };
    let mut c = Card::open();
    let mut m = Model::new();
    c.idle();
    c.w(0x41c, !0);
    c.cmd(3);
    c.adopt(&mut m);
    m.zero();
    let mut mirror = vec![0u32; WORDS];
    c.full_scan(&mut mirror);
    pin();
    let (units, stop) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicBool::new(false)));
    let worker = {
        let (units, stop) = (units.clone(), stop.clone());
        std::thread::spawn(move || {
            pin();
            let mut s = 0u64;
            while !stop.load(Relaxed) {
                std::hint::black_box(job_unit(s));
                s += 1;
                units.fetch_add(1, Relaxed);
            }
        })
    };
    let out = std::io::stdout();
    let start = std::time::Instant::now();
    let period = std::time::Duration::from_secs_f64(1.0 / hz);
    let (mut next, mut tick) = (start, start);
    let (cpu0, mut cpu_tick) = (cpu_us(), cpu_us());
    let (mut syncs, mut missed, mut tick_syncs, mut tick_units, mut tick_ms, mut words) = (0u64, 0u64, 0u64, 0u64, 0.0, 0u64);
    while start.elapsed().as_secs_f64() < secs {
        c.frame(k);
        m.frame(k);
        let t = std::time::Instant::now();
        let before = c.words_read;
        if on {
            c.mcpu_sync(&mut mirror);
        } else {
            c.full_scan(&mut mirror);
        }
        tick_ms += t.elapsed().as_secs_f64() * 1e3;
        words += c.words_read - before;
        if !on {
            c.cmd(2);
        }
        m.clear();
        assert!(mirror == m.mem, "mirror diverged from the model");
        syncs += 1;
        tick_syncs += 1;
        next += period;
        let now = std::time::Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        } else {
            missed += 1;
            next = now;
        }
        let el = tick.elapsed().as_secs_f64();
        if el >= 0.5 {
            let u = units.load(Relaxed);
            let cpu = cpu_us();
            let mut o = out.lock();
            writeln!(o, "STAT {{\"t\":{:.2},\"syncs_per_s\":{:.1},\"sync_ms\":{:.3},\"sync_cpu_pct\":{:.1},\"job_per_s\":{:.1},\"missed\":{missed}}}",
                start.elapsed().as_secs_f64(), tick_syncs as f64 / el, tick_ms / tick_syncs.max(1) as f64,
                (cpu - cpu_tick) / (el * 1e6) * 100.0, (u - tick_units) as f64 / el).unwrap();
            o.flush().unwrap();
            (tick, cpu_tick, tick_syncs, tick_units, tick_ms) = (std::time::Instant::now(), cpu, 0, u, 0.0);
        }
    }
    let el = start.elapsed().as_secs_f64();
    stop.store(true, Relaxed);
    let total_units = units.load(Relaxed);
    worker.join().unwrap();
    let sync_cpu = (cpu_us() - cpu0) / 1e6;
    let mut o = out.lock();
    writeln!(o, "DONE {{\"filter\":\"{}\",\"seconds\":{el:.2},\"writes_per_frame\":{k},\"target_hz\":{hz},\"syncs\":{syncs},\"missed\":{missed},\"sync_cpu_s\":{sync_cpu:.3},\"sync_cpu_pct\":{:.1},\"words_read\":{words},\"job_units\":{total_units},\"job_per_s\":{:.1},\"mirror_ok\":true,\"core\":{core}}}",
        if on { "on" } else { "off" }, sync_cpu / el * 100.0, total_units as f64 / el).unwrap();
    o.flush().unwrap();
}

/// CPU load width (bytes) for list/data-window reads: 4 (v34 and v35) or 8/16/32 (v35 only).
static WIDTH: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(4);
fn width() -> u32 {
    WIDTH.load(std::sync::atomic::Ordering::Relaxed)
}
/// v36: both filter modes move data by DMA (OFF: full image, ON: dirty list + lines) instead of MMIO reads.
static DMA: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
fn dma() -> bool {
    DMA.load(std::sync::atomic::Ordering::Relaxed)
}

/// v35: wide reads must return exactly what 4-byte reads return, everywhere in both windows;
/// then time a full 256 KB scan at each width.
#[cfg(windows)]
fn widetest() {
    use card::*;
    let mut c = Card::open();
    assert!(c.multi_dw(), "card does not report multi-DWORD reads - flash the v35 image first");
    let mut m = Model::new();
    c.idle();
    c.w(0x41c, !0);
    c.w(0x418, 0x1357_9bdf);
    c.cmd(3);
    c.adopt(&mut m);
    m.zero();
    c.frame(200_000);
    m.frame(200_000);
    c.check_counters(&m, "widetest fill");
    let mut checks = 0;
    for win in [0usize, 1, 63, 127] {
        c.w(0x408, (win * WIN) as u32);
        let mut base = [0u32; WIN];
        c.rd_w(0x800, &mut base, 4);
        assert_eq!(&base[..], &m.mem[win * WIN..(win + 1) * WIN], "window {win}: 4-byte reads != model");
        for w in [8u32, 16, 32] {
            let mut got = [0u32; WIN];
            c.rd_w(0x800, &mut got, w);
            assert_eq!(got, base, "window {win}: {w}-byte reads != 4-byte reads");
            // short and odd-placed reads inside the window
            for (off, n) in [(0usize, w as usize / 4), (w as usize / 4, 2 * w as usize / 4), (496, 16), (32, 64)] {
                let mut g = vec![0u32; n];
                c.rd_w(0x800 + (off * 4) as u32, &mut g, w);
                assert_eq!(&g[..], &base[off..off + n], "window {win} w{w} off {off} n {n}");
                checks += 1;
            }
            checks += 1;
        }
    }
    // list window: wide reads == 4-byte reads
    c.w(0x40c, 0);
    let (mut a4, mut a32) = ([0u32; 128], [0u32; 128]);
    c.rd_w(0x600, &mut a4, 4);
    for w in [8u32, 16, 32] {
        c.rd_w(0x600, &mut a32, w);
        assert_eq!(a4, a32, "list window: {w}-byte reads != 4-byte reads");
        checks += 1;
    }
    println!("WIDE_READ_TEST_PASS checks={checks}");
    let mut mirror = vec![0u32; WORDS];
    for w in [4u32, 8, 16, 32] {
        WIDTH.store(w, std::sync::atomic::Ordering::Relaxed);
        let mut best = f64::MAX;
        for _ in 0..5 {
            let t = std::time::Instant::now();
            c.full_scan(&mut mirror);
            best = best.min(t.elapsed().as_secs_f64() * 1e3);
        }
        assert!(mirror == m.mem, "full scan at width {w} != model");
        println!("full 256 KB scan, {w:>2}-byte loads: {best:>7.2} ms  ({:.1} MB/s)", 0.262144 / (best / 1e3));
    }
}

fn main() {
    let mut a: Vec<String> = std::env::args().collect();
    if let Some(i) = a.iter().position(|s| s == "--width") {
        let w: u32 = a.get(i + 1).and_then(|s| s.parse().ok()).expect("--width 4|8|16|32");
        assert!([4, 8, 16, 32].contains(&w), "--width 4|8|16|32");
        WIDTH.store(w, std::sync::atomic::Ordering::Relaxed);
        a.drain(i..i + 2);
    }
    if let Some(i) = a.iter().position(|s| s == "--dma") {
        DMA.store(true, std::sync::atomic::Ordering::Relaxed);
        a.remove(i);
        #[cfg(windows)]
        {
            #[link(name = "winmm")]
            extern "system" {
                fn timeBeginPeriod(ms: u32) -> u32;
            }
            // SAFETY: plain Win32 call; 1 ms timer resolution so DMA waits can sleep instead of spin.
            unsafe { timeBeginPeriod(1) };
        }
    }
    #[cfg(windows)]
    match a.get(1).map(String::as_str) {
        Some("widetest") => return widetest(),
        Some("run") => {
            let num = |i: usize, d: f64| a.get(i).map_or(d, |s| s.parse().unwrap());
            return gui_run(a.get(2).map_or(true, |s| s == "on"), num(3, 20.0), num(4, 64.0) as u32, num(5, 30.0), num(6, 2.0) as u32);
        }
        Some("test") => return test(),
        Some("dmaprobe") => return dmaprobe(),
        Some("bench") => return bench(&a[2], a.get(3).map_or(5, |s| s.parse().unwrap())),
        Some("demo") => {
            let secs = a.get(2).map_or(30.0, |s| s.parse().unwrap());
            let on = a.get(3).map_or(true, |s| s == "on");
            let k = a.get(4).map_or(64, |s| s.parse().unwrap());
            let hz = a.get(5).map_or(30.0, |s| s.parse().unwrap());
            return demo(secs, on, k, hz);
        }
        _ => {}
    }
    eprintln!("usage: mcpu-scan [--width 4|8|16|32] test | widetest | bench OUT.jsonl [REPS] | demo SECONDS on|off K HZ | run on|off SECS K HZ CORE   (as Administrator; v34 image, or v35 for --width > 4 and widetest)");
    let _ = a;
    std::process::exit(2);
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Cross-check against the RTL testbench (tb_scan.sv, xsim): from a zeroed buffer with seed
    /// 0x2545f491 and full mask, 3000 producer writes dirty 2144 lines; 200000 more saturate all 4096.
    #[test]
    fn model_matches_rtl_testbench() {
        let mut m = Model::new();
        m.x = 0x2545_f491;
        m.frame(3000);
        assert_eq!(m.list.len(), 2144);
        m.frame(200_000);
        assert_eq!(m.list.len(), 4096);
        m.clear();
        assert!(m.list.is_empty() && !m.dirty.iter().any(|&d| d));
    }
    #[test]
    fn mask_zero_changes_nothing() {
        let mut m = Model::new();
        m.mask = 0;
        m.frame(5000);
        assert!(m.list.is_empty());
        assert_eq!((m.seen, m.changed, m.frames), (5000, 0, 1));
    }
}
