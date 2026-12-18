use mcpu_node_fabric::model;
#[cfg(windows)]
use mcpu_node_fabric::serial;
use model::*;
#[cfg(windows)]
#[path = "pcie.rs"]
mod pcie;
#[cfg(windows)]
use std::io::Read;
use std::{
    fs::File,
    io::{BufWriter, Write},
    time::Instant,
};
fn hex(p: &[u8]) -> String {
    const H: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(p.len() * 2);
    for &b in p {
        s.push(H[(b >> 4) as usize] as char);
        s.push(H[(b & 15) as usize] as char);
    }
    s
}
fn number(s: &str) -> u64 {
    if let Some(v) = s.strip_prefix("0x") {
        u64::from_str_radix(v, 16).expect("hex integer")
    } else {
        s.parse().expect("integer")
    }
}
struct Harness {
    model: Model,
    count: usize,
    legacy: bool,
    fixtures: Option<BufWriter<File>>,
    raw: Option<BufWriter<File>>,
    #[cfg(windows)]
    port: Option<File>,
    #[cfg(windows)]
    pcie: Option<pcie::Pcie>,
    pcie_mismatches: usize,
    pcie_skipped: usize,
    last_reply: [u8; 160],
    last_wall: f64,
}
impl Harness {
    fn send_packet(&mut self, p: [u8; 24]) {
        let expected = self.model.apply(&p);
        let start = Instant::now();
        #[cfg(windows)]
        if let Some(link) = &mut self.pcie {
            match link.exchange(&p).unwrap() {
                None => {
                    self.pcie_skipped += 1;
                    eprintln!("SKIP command={} UART framing-layer frame has no mailbox equivalent", self.count);
                }
                Some(q) => {
                    let wall = start.elapsed().as_secs_f64();
                    self.last_reply = q;
                    self.last_wall = wall;
                    if let Some(raw) = &mut self.raw {
                        writeln!(raw, "{{\"request\":\"{}\",\"response\":\"{}\",\"wall_seconds\":{:.9}}}", hex(&p), hex(&q), wall).unwrap();
                    }
                    if q != expected {
                        self.pcie_mismatches += 1;
                        let diff: Vec<usize> = (0..160).filter(|&i| q[i] != expected[i]).collect();
                        if self.pcie_mismatches <= 20 {
                            eprintln!("DIFF command={} op={} bytes={:?}", self.count, p[3], diff);
                        }
                    }
                }
            }
        }
        #[cfg(windows)]
        if let Some(port) = &mut self.port {
            port.write_all(&p).unwrap();
            port.flush().unwrap();
            let mut q = [0; 160];
            port.read_exact(&mut q).unwrap();
            if let Some(raw) = &mut self.raw {
                writeln!(
                    raw,
                    "{{\"request\":\"{}\",\"response\":\"{}\",\"wall_seconds\":{:.9}}}",
                    hex(&p),
                    hex(&q),
                    start.elapsed().as_secs_f64()
                )
                .unwrap();
                raw.flush().unwrap();
            }
            if q != expected {
                for i in 0..160 {
                    if q[i] != expected[i] {
                        eprintln!(
                            "DIFF command={} byte={} actual={} expected={}",
                            self.count, i, q[i], expected[i]
                        );
                    }
                }
                panic!("physical mismatch");
            }
        }
        let _ = start;
        if let Some(f) = &mut self.fixtures {
            writeln!(f, "{} {}", hex(&p), hex(&expected)).unwrap();
        }
        if p[3] == 8 && expected[6] == 0 {
            let reply = mcpu_node_fabric::Reply::parse(expected, p[4], p[3]).unwrap();
            println!(
                "PREPARED_FRAME context={} epoch={} generation={} values={:?}",
                reply.frame_context(),
                reply.frame_epoch(),
                reply.frame_generation(),
                reply.entries().collect::<Vec<_>>()
            );
        }
        self.count += 1;
    }
    fn command(&mut self, op: u8, flags: u8, args: [u8; 16]) {
        let flags = if op == 7 && self.legacy {
            flags | 16
        } else {
            flags
        };
        self.send_packet(request(op, flags, args, self.count as u8));
    }
    fn reset(&mut self) {
        self.command(1, 0, [0; 16]);
    }
    fn node(&mut self, i: u8, n: Node) {
        let mut a = [0; 16];
        a[..5].copy_from_slice(&[i, n.op, n.a, n.b, n.flags]);
        put(&mut a, 5, n.mask as u64, 4);
        put(&mut a, 9, n.imm as u64, 4);
        self.command(2, 0, a);
    }
    fn window(&mut self, bank: u8, row: u16) {
        let mut a = [0; 16];
        a[0] = bank;
        put(&mut a, 1, row as u64, 2);
        self.command(3, 0, a);
    }
    fn memory(&mut self, bank: u8, row: u16, value: u16) {
        let mut a = [0; 16];
        a[0] = bank;
        put(&mut a, 1, row as u64, 2);
        put(&mut a, 3, value as u64, 2);
        self.command(5, 0, a);
        a[3] = 0;
        a[4] = 0;
        self.command(6, 0, a);
    }
    fn commit(&mut self) {
        self.command(4, 0, [0; 16]);
    }
    fn tick(&mut self, n: u16, flags: u8, step: u16, seed: u32, shift: u8) {
        self.tick_at(n, flags, step, seed, shift, 0);
    }
    fn tick_at(&mut self, n: u16, flags: u8, step: u16, seed: u32, shift: u8, cursor: u16) {
        let mut a = [0; 16];
        put(&mut a, 0, n as u64, 2);
        put(&mut a, 2, step as u64, 2);
        put(&mut a, 4, seed as u64, 4);
        a[8] = shift;
        put(&mut a, 9, cursor as u64, 2);
        self.command(7, flags, a);
    }
    fn complete_tick(&mut self, n: u16, flags: u8, step: u16, seed: u32, shift: u8) {
        let mut left = n;
        let mut cursor = 0;
        if flags & 2 == 0 && self.model.queue.len() == 16 {
            self.drain();
        }
        while left > 0 {
            let before = self.model.ticks;
            self.tick_at(left, flags, step, seed, shift, cursor);
            let progressed = self.model.ticks - before;
            assert!(
                progressed > 0 && progressed <= left as u64,
                "run made no progress"
            );
            left -= progressed as u16;
            cursor = self.model.cursor;
            if left > 0 {
                self.drain();
            }
        }
    }
    fn drain(&mut self) {
        while !self.model.queue.is_empty() {
            self.command(8, 0, [0; 16]);
        }
    }
    fn read_nodes(&mut self) {
        for i in 0..16 {
            let mut a = [0; 16];
            a[0] = i;
            self.command(9, 0, a);
        }
    }
    fn transport_campaign(&mut self) {
        self.reset();
        self.command(0, 0, [0; 16]);
        self.memory(31, 2047, 65535);
        self.node(
            0,
            Node {
                op: 1,
                a: 31,
                b: 48,
                flags: 3,
                mask: u32::MAX,
                imm: 0,
            },
        );
        self.window(31, 2047);
        self.commit();
        self.tick(2, 0, 0, 0, 0);
        self.drain();
        self.read_nodes();
        self.command(8, 0, [0; 16]);
        self.command(99, 0, [0; 16]);
        let mut p = request(0, 0, [0; 16], self.count as u8);
        p[23] ^= 1;
        self.send_packet(p);
        let mut p = request(0, 0, [0; 16], self.count as u8);
        p[2] = 7;
        let c = crc(&p[2..22]);
        put(&mut p, 22, c as u64, 2);
        self.send_packet(p);
        self.reset();
        self.command(0, 0, [0; 16]);
    }
    /// Control A: identical case setup, then alternating RUNs with the change filter ON (flags 2)
    /// and OFF (flags 3 = force evaluation). Every reply is still checked against the golden model.
    /// One JSON line per measured RUN with hardware counter deltas and the PCIe round-trip time.
    fn control_a(&mut self, path: &str, repeats: usize) {
        let mut out = BufWriter::new(File::create(path).unwrap());
        let field = |q: &[u8; 160], o: usize, n: usize| -> u64 { q[o..o + n].iter().enumerate().fold(0, |v, (i, &b)| v | ((b as u64) << (8 * i))) };
        for c in model::bench::cases() {
            self.legacy = false;
            self.reset();
            for &(bank, row, value) in &c.writes {
                self.memory(bank, row, value);
            }
            for (i, n) in c.nodes.iter().copied().enumerate() {
                self.node(i as u8, n);
            }
            self.commit();
            self.tick(c.count, 2, c.step, 0, 0); // warm-up, identical for both arms
            self.tick(c.count, 3, c.step, 0, 0);
            for repeat in 0..repeats {
                // alternate the order each repeat so neither arm always runs first
                let order: [(u8, &str); 2] = if repeat % 2 == 0 { [(2, "filter_on"), (3, "filter_off")] } else { [(3, "filter_off"), (2, "filter_on")] };
                for (flags, arm) in order {
                    let before = self.last_reply;
                    let model_before = (self.model.evals, self.model.suppressed, self.model.cycles, self.model.bulk_ticks, self.model.ticks);
                    self.tick(c.count, flags, c.step, 0, 0);
                    let q = self.last_reply;
                    let d = |o: usize| field(&q, o, 8).wrapping_sub(field(&before, o, 8));
                    let m = (self.model.evals - model_before.0, self.model.suppressed - model_before.1, self.model.cycles - model_before.2, self.model.bulk_ticks - model_before.3, self.model.ticks - model_before.4);
                    writeln!(out,
                        "{{\"case\":\"{}\",\"rows\":{},\"arm\":\"{arm}\",\"repeat\":{repeat},\"status\":{},\"evaluations\":{},\"suppressed\":{},\"kernel_cycles\":{},\"bulk_ticks\":{},\"ticks\":{},\"model_evaluations\":{},\"model_suppressed\":{},\"model_cycles\":{},\"model_bulk_ticks\":{},\"model_ticks\":{},\"pcie_round_trip_s\":{:.9}}}",
                        c.name, c.count, q[6], d(24), d(32), d(123), d(143), d(16), m.0, m.1, m.2, m.3, m.4, self.last_wall).unwrap();
                }
            }
            out.flush().unwrap();
        }
    }
    fn benchmark_campaign(&mut self, cap: u16) {
        for mut c in model::bench::cases() {
            c.count = c.count.min(cap);
            for legacy in [false, true] {
                self.legacy = legacy;
                self.reset();
                for &(bank, row, value) in &c.writes {
                    self.memory(bank, row, value);
                }
                for (i, n) in c.nodes.iter().copied().enumerate() {
                    self.node(i as u8, n);
                }
                self.commit();
                self.tick(c.count, 2, c.step, 0, 0);
                self.tick(c.count, 2, c.step, 0, 0);
                for repeat in 0..3 {
                    println!("BENCH_RUN {{\"name\":\"{}\",\"ticks\":{},\"legacy\":{},\"repeat\":{},\"command\":{}}}",c.name,c.count,legacy,repeat,self.count);
                    self.tick(c.count, 2, c.step, 0, 0);
                    self.read_nodes();
                }
            }
        }
        self.legacy = false;
        self.reset();
        self.command(0, 0, [0; 16]);
    }
    fn campaign(&mut self) {
        self.reset();
        self.command(0, 0, [0; 16]);
        self.command(8, 0, [0; 16]);
        // All memory banks, boundary/window wraps and direct physical writes/readbacks.
        for bank in 0..32 {
            for row in [0, 1, 2047, (bank * 61) % 2048] {
                self.memory(bank as u8, row as u16, (bank * 1901 + row) as u16);
            }
        }
        for i in 0..16 {
            self.node(
                i,
                Node {
                    op: 1,
                    a: i,
                    b: 48,
                    flags: 3,
                    mask: u32::MAX,
                    imm: 0,
                },
            );
            self.window(i, 2047);
        }
        self.tick(1, 0, 0, 0, 0); // Staged graph is not active yet.
        self.commit();
        self.tick(3, 0, 1, 0, 0);
        self.drain();
        self.read_nodes();
        for i in 0..16 {
            self.node(
                i,
                Node {
                    op: 1,
                    a: i + 16,
                    b: 48,
                    flags: 3,
                    mask: 0xff,
                    imm: 0,
                },
            );
            self.window(i + 16, (i as u16 + 16) * 61);
        }
        self.tick(1, 0, 0, 0, 0);
        self.drain();
        self.commit();
        self.tick(2, 0, 0, 0, 0);
        self.drain();
        // Sensor changes, a threshold and a delayed Boolean combination.
        self.reset();
        for (i, n) in [
            Node {
                op: 1,
                a: 0,
                b: 48,
                flags: 3,
                mask: 255,
                imm: 0,
            },
            Node {
                op: 9,
                a: 1,
                b: 48,
                flags: 3,
                mask: u32::MAX,
                imm: 50,
            },
            Node {
                op: 2,
                a: 32,
                b: 33,
                flags: 3,
                mask: 1,
                imm: 0,
            },
        ]
        .into_iter()
        .enumerate()
        {
            self.node(i as u8, n);
        }
        self.commit();
        for (a, b) in [(1, 10), (257, 10), (257, 70), (0, 70), (1, 70), (1, 70)] {
            self.memory(0, 0, a);
            self.memory(1, 0, b);
            self.tick(3, 0, 0, 0, 0);
            self.drain();
        }
        // Every operator, feedback, epoch dependencies, masks and timer behavior.
        self.reset();
        for i in 0..16 {
            let op = i % 15 + 1;
            self.node(
                i,
                Node {
                    op,
                    a: if i % 3 == 0 { 32 + (i + 15) % 16 } else { 49 },
                    b: 48,
                    flags: if op == 15 { 15 } else { 11 },
                    mask: if i == 11 { 0 } else { u32::MAX },
                    imm: i as u32 + 3,
                },
            );
        }
        self.commit();
        self.tick(12, 0, 0, 0, 0);
        self.drain();
        self.read_nodes();
        // Same graph/data under relevance and full-recompute diagnostic controls.
        for mode in [2, 3] {
            self.reset();
            for i in 0..16 {
                self.memory(i, 0, i as u16 + 1);
                self.node(
                    i,
                    Node {
                        op: i % 14 + 1,
                        a: i,
                        b: 48,
                        flags: 3,
                        mask: 65535,
                        imm: 17,
                    },
                );
            }
            self.commit();
            self.tick(4096, mode, 0, 0, 0);
            self.read_nodes();
        }
        // Sparse and dense autonomous sources; each result still checked by oracle.
        for mode in [4, 5, 8, 9] {
            self.reset();
            for i in 0..16 {
                self.node(
                    i,
                    Node {
                        op: 7,
                        a: i,
                        b: 48,
                        flags: 3,
                        mask: 65535,
                        imm: 200,
                    },
                );
            }
            self.commit();
            self.tick(64, mode | 2, 0, 1234, 2);
            self.read_nodes();
        }
        // Full queue must stop exactly at a tick boundary, preserving all queued frames.
        self.reset();
        self.node(
            0,
            Node {
                op: 15,
                a: 48,
                b: 48,
                flags: 7,
                mask: u32::MAX,
                imm: 31,
            },
        );
        self.node(
            1,
            Node {
                op: 8,
                a: 32,
                b: 48,
                flags: 3,
                mask: u32::MAX,
                imm: 0,
            },
        );
        self.commit();
        self.tick(100, 0, 0, 0, 0);
        self.tick(1, 0, 0, 0, 0);
        self.drain();
        self.tick(20, 0, 0, 0, 0);
        self.drain();
        self.tick(4, 0, 0, 0, 0);
        self.drain();
        self.command(8, 0, [0; 16]);
        // Config commits preserve old queued generations; new dependencies must re-evaluate.
        self.tick(3, 0, 0, 0, 0);
        self.node(
            0,
            Node {
                op: 1,
                a: 48,
                b: 48,
                flags: 11,
                mask: u32::MAX,
                imm: 99,
            },
        );
        self.commit();
        self.tick(3, 0, 0, 0, 0);
        self.drain();
        // Deterministic mixed configuration/memory tests.
        let mut rng = 0x7139bcd1u32;
        for k in 0..160 {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            let i = (rng & 15) as u8;
            match k % 5 {
                0 => self.node(
                    i,
                    Node {
                        op: (rng % 14 + 1) as u8,
                        a: ((rng >> 8) % 50) as u8,
                        b: ((rng >> 16) % 50) as u8,
                        flags: 3,
                        mask: rng,
                        imm: rng.rotate_left(7),
                    },
                ),
                1 => {
                    self.commit();
                    self.tick(2, 0, 0, 0, 0);
                    self.drain();
                }
                2 => self.memory(
                    (rng & 31) as u8,
                    ((rng >> 5) & 2047) as u16,
                    (rng >> 16) as u16,
                ),
                3 => {
                    self.window((rng & 31) as u8, ((rng >> 5) & 2047) as u16);
                    self.commit();
                }
                _ => {
                    self.tick(4, 2, 2047, rng, 0);
                    self.read_nodes();
                }
            }
        }
        // Invalid descriptors, source IDs, reserved bits, flags, addresses and packets.
        for (op, f, a) in [
            (2, 0, {
                let mut a = [0; 16];
                a[1] = 15;
                a
            }),
            (2, 0, {
                let mut a = [0; 16];
                a[1] = 1;
                a[2] = 50;
                a
            }),
            (5, 0, {
                let mut a = [0; 16];
                a[0] = 32;
                a
            }),
            (6, 0, {
                let mut a = [0; 16];
                a[2] = 8;
                a
            }),
            (7, 12, {
                let mut a = [0; 16];
                a[0] = 1;
                a
            }),
            (7, 0, [0; 16]),
            (0, 1, [0; 16]),
            (7, 0, {
                let mut a = [0; 16];
                a[0] = 1;
                put(&mut a, 9, 2048, 2);
                a
            }),
            (7, 0, {
                let mut a = [0; 16];
                a[0] = 1;
                a[11] = 1;
                a
            }),
            (7, 32, {
                let mut a = [0; 16];
                a[0] = 1;
                a
            }),
            (99, 0, [0; 16]),
        ] {
            self.command(op, f, a);
        }
        let mut p = request(0, 0, [0; 16], self.count as u8);
        p[23] ^= 1;
        self.send_packet(p);
        let mut p = request(0, 0, [0; 16], self.count as u8);
        p[2] = 7;
        let c = crc(&p[2..22]);
        put(&mut p, 22, c as u64, 2);
        self.send_packet(p);
        self.reset();
        self.command(0, 0, [0; 16]);
    }
    fn read_contexts(&mut self) {
        for c in 0..4 {
            let mut a = [0; 16];
            a[0] = c;
            self.command(13, 0, a);
            for n in 0..16 {
                a[1] = n;
                self.command(12, 0, a);
            }
        }
    }
    fn context_adversarial(&mut self) {
        self.reset();
        self.node(
            0,
            Node {
                op: 1,
                a: 48,
                b: 48,
                flags: 11,
                mask: u32::MAX,
                imm: 17,
            },
        );
        self.node(
            1,
            Node {
                op: 15,
                a: 48,
                b: 48,
                flags: 7,
                mask: u32::MAX,
                imm: 31,
            },
        );
        self.commit();
        self.context_at(10, 37, 0, 17, 2047, 3);
        self.command(14, 0, [0; 16]);
        self.context_at(10, 21, 0, 17, 271, 3);
        self.drain();
        self.context_at(10, 21, 2, 17, 271, 3);
        let mut tests = Vec::new();
        let mut good = [0; 16];
        put(&mut good, 0, 1, 2);
        tests.push(request(10, 0, [0; 16], 0));
        for (o, v) in [(2, 2048), (4, 2048), (6, 4), (7, 1)] {
            let mut a = good;
            put(&mut a, o, v, if o < 6 { 2 } else { 1 });
            tests.push(request(10, 0, a, 0));
        }
        tests.push(request(10, 4, good, 0));
        tests.push(request(11, 128, good, 0));
        for (op, a) in [
            (12, [4, 0]),
            (12, [0, 16]),
            (13, [4, 0]),
            (13, [0, 1]),
            (14, [1, 0]),
        ] {
            let mut v = [0; 16];
            v[..2].copy_from_slice(&a);
            tests.push(request(op, 0, v, 0));
        }
        let mut a = [0; 16];
        a[2] = 1;
        tests.push(request(12, 0, a, 0));
        a = [0; 16];
        a[4] = 1;
        tests.push(request(15, 0, a, 0));
        tests.push(request(14, 1, [0; 16], 0));
        tests.push(request(15, 2, [0; 16], 0));
        tests.push(request(255, 0, [0; 16], 0));
        let mut bad = request(10, 0, good, 0);
        bad[23] ^= 1;
        tests.push(bad);
        let mut bad = request(14, 0, [0; 16], 0);
        bad[2] = 9;
        let c = crc(&bad[2..22]);
        put(&mut bad, 22, c as u64, 2);
        tests.push(bad);
        for (index, mut bad) in tests.into_iter().enumerate() {
            bad[4] = self.count as u8;
            let c = crc(&bad[2..22]);
            put(&mut bad, 22, c as u64, 2);
            if index == 17 {
                bad[23] ^= 1;
            }
            self.send_packet(bad);
            self.context_at(10, 4, 2, 0, 0, 0);
            self.read_contexts();
        }
        self.command(14, 0, [0; 16]);
        self.context_at(10, 65535, 2, 2047, 2047, 3);
        self.read_contexts();
        self.reset();
        self.command(0, 0, [0; 16]);
    }
    fn context_at(&mut self, op: u8, n: u16, flags: u8, step: u16, cursor: u16, context: u8) {
        let mut a = [0; 16];
        put(&mut a, 0, n as u64, 2);
        put(&mut a, 2, step as u64, 2);
        put(&mut a, 4, cursor as u64, 2);
        a[6] = context;
        println!("CONTEXT_RUN {{\"command\":{},\"op\":{},\"count\":{},\"flags\":{},\"step\":{},\"offset\":{},\"context\":{}}}",self.count,op,n,flags,step,cursor,context);
        self.command(op, flags, a);
    }
    fn context_complete(
        &mut self,
        op: u8,
        n: u16,
        flags: u8,
        step: u16,
        mut cursor: u16,
        mut context: u8,
    ) {
        let mut left = n;
        if flags & 2 == 0 && self.model.queue.len() == 16 {
            self.drain();
        }
        while left > 0 {
            let before = self.model.ticks;
            self.context_at(op, left, flags, step, cursor, context);
            let done = self.model.ticks - before;
            assert!(done > 0 && done <= left as u64);
            left -= done as u16;
            cursor = self.model.cursor;
            context = self.model.next_context;
            if left > 0 {
                self.drain();
            }
        }
    }
    fn script(&mut self, path: &str) {
        for (line_no, line) in std::fs::read_to_string(path).unwrap().lines().enumerate() {
            let line = line.split('#').next().unwrap().trim();
            if line.is_empty() {
                continue;
            }
            let t: Vec<_> = line.split_whitespace().collect();
            let v: Vec<_> = t[1..].iter().map(|s| number(s)).collect();
            match (t[0], v.as_slice()) {
                (
                    "interleave" | "serialctx" | "interleavepart" | "serialctxpart",
                    [n, f, step, offset, context],
                ) => {
                    assert!(
                        *n > 0
                            && *n <= 65535
                            && *f < 4
                            && *step < 2048
                            && *offset < 2048
                            && *context < 4
                    );
                    let op = if t[0].starts_with("interleave") {
                        10
                    } else {
                        11
                    };
                    if t[0].ends_with("part") {
                        self.context_at(
                            op,
                            *n as u16,
                            *f as u8,
                            *step as u16,
                            *offset as u16,
                            *context as u8,
                        );
                    } else {
                        self.context_complete(
                            op,
                            *n as u16,
                            *f as u8,
                            *step as u16,
                            *offset as u16,
                            *context as u8,
                        );
                    }
                }
                ("contextnode", [context, node]) => {
                    assert!(*context < 4 && *node < 16);
                    let mut a = [0; 16];
                    a[0] = *context as u8;
                    a[1] = *node as u8;
                    self.command(12, 0, a);
                }
                ("contextepoch", [context]) => {
                    assert!(*context < 4);
                    let mut a = [0; 16];
                    a[0] = *context as u8;
                    self.command(13, 0, a);
                }
                ("clearcontexts", []) => self.command(14, 0, [0; 16]),
                ("fill", [seed, stride]) => {
                    assert!(*seed <= 65535 && *stride <= 65535);
                    let mut a = [0; 16];
                    put(&mut a, 0, *seed, 2);
                    put(&mut a, 2, *stride, 2);
                    self.command(15, 0, a);
                }
                ("readmemory", [bank, row]) => {
                    assert!(*bank < 32 && *row < 2048);
                    let mut a = [0; 16];
                    a[0] = *bank as u8;
                    put(&mut a, 1, *row, 2);
                    self.command(6, 0, a);
                }
                ("runpart", [n, f, step, seed, shift, cursor]) => {
                    assert!(
                        *n > 0
                            && *n <= 65535
                            && *f < 32
                            && *step < 2048
                            && *seed <= u32::MAX as u64
                            && *shift < 16
                            && *cursor < 2048
                    );
                    self.tick_at(
                        *n as u16,
                        *f as u8,
                        *step as u16,
                        *seed as u32,
                        *shift as u8,
                        *cursor as u16,
                    );
                }
                ("readnode", [i]) => {
                    assert!(*i < 16);
                    let mut a = [0; 16];
                    a[0] = *i as u8;
                    self.command(9, 0, a);
                }
                ("reset", []) => self.reset(),
                ("commit", []) => self.commit(),
                ("query", []) => self.command(0, 0, [0; 16]),
                ("drain", []) => self.drain(),
                ("node", [i, op, a, b, f, m, k]) => {
                    assert!(
                        *i < 16
                            && *op <= 15
                            && *a <= 49
                            && *b <= 49
                            && *f < 32
                            && *m <= u32::MAX as u64
                            && *k <= u32::MAX as u64
                    );
                    self.node(
                        *i as u8,
                        Node {
                            op: *op as u8,
                            a: *a as u8,
                            b: *b as u8,
                            flags: *f as u8,
                            mask: *m as u32,
                            imm: *k as u32,
                        },
                    );
                }
                ("window", [b, r]) => {
                    assert!(*b < 32 && *r < 2048);
                    self.window(*b as u8, *r as u16);
                }
                ("memory", [b, r, v]) => {
                    assert!(*b < 32 && *r < 2048 && *v <= 65535);
                    self.memory(*b as u8, *r as u16, *v as u16);
                }
                ("tick", [n, f, step, seed, shift]) => {
                    assert!(
                        *n > 0
                            && *n <= 65535
                            && *f < 32
                            && *step < 2048
                            && *seed <= u32::MAX as u64
                            && *shift < 16
                    );
                    self.complete_tick(
                        *n as u16,
                        *f as u8,
                        *step as u16,
                        *seed as u32,
                        *shift as u8,
                    );
                }
                _ => panic!("invalid script line {}", line_no + 1),
            }
        }
    }
}
fn main() {
    let a: Vec<_> = std::env::args().collect();
    let mode = a
        .get(1)
        .expect("--fixtures FILE | --hardware COM5 RAW | --run SCRIPT COM5 RAW");
    let mut h = Harness {
        model: Model::default(),
        count: 0,
        legacy: false,
        fixtures: None,
        raw: None,
        #[cfg(windows)]
        port: None,
        #[cfg(windows)]
        pcie: None,
        pcie_mismatches: 0,
        pcie_skipped: 0,
        last_reply: [0; 160],
        last_wall: 0.0,
    };
    #[cfg(windows)]
    if let Some(m) = mode.strip_prefix("--pcie-") {
        // --pcie-campaign | --pcie-context | --pcie-bench | --pcie-legacy  RAW.jsonl
        h.pcie = Some(pcie::Pcie::open().expect("open \\\\.\\McpuBar0 (run as Administrator; driver loaded?)"));
        h.raw = Some(BufWriter::new(File::create(&a[2]).unwrap()));
        let t = Instant::now();
        match m {
            "campaign" => h.campaign(),
            "legacy" => {
                h.legacy = true;
                h.campaign()
            }
            "context" => h.context_adversarial(),
            "bench" => h.benchmark_campaign(u16::MAX),
            "control-a" => h.control_a(&a[3], 7),
            _ => panic!("unknown pcie mode"),
        }
        if let Some(r) = &mut h.raw {
            r.flush().unwrap();
        }
        println!(
            "PCIE_{} commands={} mismatched={} skipped_uart_framing={} wall_seconds={:.6}",
            m.to_uppercase(),
            h.count,
            h.pcie_mismatches,
            h.pcie_skipped,
            t.elapsed().as_secs_f64()
        );
        std::process::exit(if h.pcie_mismatches == 0 { 0 } else { 3 });
    }
    match mode.as_str() {
        "--context-fixtures" => {
            h.fixtures = Some(BufWriter::new(File::create(&a[2]).unwrap()));
            h.context_adversarial();
            println!("CONTEXT_ADVERSARIAL_PASS commands={}", h.count);
            return;
        }
        #[cfg(windows)]
        "--context-hardware" => {
            h.port = Some(serial::open(&a[2]).unwrap());
            h.raw = Some(BufWriter::new(File::create(&a[3]).unwrap()));
            h.context_adversarial();
            println!("CONTEXT_ADVERSARIAL_PHYSICAL_PASS commands={}", h.count);
            return;
        }
        "--bench-fixtures" | "--bounded-bench-fixtures" => {
            h.fixtures = Some(BufWriter::new(File::create(&a[2]).unwrap()));
            h.benchmark_campaign(if mode == "--bounded-bench-fixtures" {
                2048
            } else {
                u16::MAX
            });
            println!("BENCH_FIXTURES_PASS commands={}", h.count);
            return;
        }
        #[cfg(windows)]
        "--bench-hardware" => {
            h.port = Some(serial::open(&a[2]).unwrap());
            h.raw = Some(BufWriter::new(File::create(&a[3]).unwrap()));
            h.benchmark_campaign(u16::MAX);
            println!("BENCH_PHYSICAL_PASS commands={}", h.count);
            return;
        }
        "--bench-export" => {
            model::bench::export(&a[2]);
            return;
        }
        "--cpu-bench" => {
            model::bench::run(&a[2]);
            return;
        }
        "--script-fixtures" => {
            h.fixtures = Some(BufWriter::new(File::create(&a[3]).unwrap()));
            h.reset();
            h.script(&a[2]);
            println!("SCRIPT_FIXTURES_PASS commands={}", h.count);
            return;
        }
        "--transport-fixtures" => {
            h.fixtures = Some(BufWriter::new(File::create(&a[2]).unwrap()));
            h.transport_campaign();
            println!("TRANSPORT_FIXTURES_PASS commands={}", h.count);
            return;
        }
        "--legacy-fixtures" => {
            h.legacy = true;
            h.fixtures = Some(BufWriter::new(File::create(&a[2]).unwrap()));
        }
        "--fixtures" => h.fixtures = Some(BufWriter::new(File::create(&a[2]).unwrap())),
        #[cfg(windows)]
        "--hardware" | "--legacy-hardware" => {
            h.legacy = mode == "--legacy-hardware";
            h.port = Some(serial::open(&a[2]).unwrap());
            h.raw = Some(BufWriter::new(File::create(&a[3]).unwrap()));
        }
        #[cfg(windows)]
        "--run" => {
            h.port = Some(serial::open(&a[3]).unwrap());
            h.raw = Some(BufWriter::new(File::create(&a[4]).unwrap()));
            h.reset();
            h.script(&a[2]);
            println!("SCRIPT_PASS commands={}", h.count);
            return;
        }
        _ => panic!("unknown mode"),
    }
    h.campaign();
    println!("CAMPAIGN_PASS commands={}", h.count);
}
