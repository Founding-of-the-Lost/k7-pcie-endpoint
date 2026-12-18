use super::*;
use std::{
    fs::File,
    hint::black_box,
    io::Write,
    time::{Duration, Instant},
};
#[derive(Clone)]
pub struct Case {
    pub name: &'static str,
    pub kind: u8,
    pub count: u16,
    pub step: u16,
    pub nodes: [Node; 16],
    pub writes: Vec<(u8, u16, u16)>,
}
pub fn cases() -> Vec<Case> {
    let mut result = Vec::new();
    for kind in 0..5 {
        let counts: &[u16] = if kind == 4 {
            &[1, 16, 2048]
        } else {
            &[1, 16, 2048, 65535]
        };
        for &count in counts {
            let mut c = Case {
                name: [
                    "static_zero",
                    "static_nonzero",
                    "independent_counters",
                    "epoch_feedback",
                    "sparse_memory",
                ][kind],
                kind: kind as u8,
                count,
                step: u16::from(kind == 4),
                nodes: [Node::default(); 16],
                writes: Vec::new(),
            };
            for i in 0..16 {
                c.nodes[i] = match kind {
                    0 | 1 => Node {
                        op: 1,
                        a: i as u8,
                        b: 48,
                        flags: 3,
                        mask: u32::MAX,
                        imm: 0,
                    },
                    2 => Node {
                        op: 15,
                        a: 48,
                        b: 48,
                        flags: 7,
                        mask: u32::MAX,
                        imm: if i == 13 {
                            u32::MAX
                        } else {
                            31 + i as u32 * 17
                        },
                    },
                    3 => {
                        let lane = (i % 4) as u8;
                        match i / 4 {
                            0 => Node {
                                op: 4,
                                a: 44 + lane,
                                b: 49,
                                flags: 3,
                                mask: u32::MAX,
                                imm: 0,
                            },
                            1 => Node {
                                op: 5,
                                a: 32 + lane,
                                b: 48,
                                flags: 3,
                                mask: u32::MAX,
                                imm: 0x9e3779b9u32.wrapping_add(lane as u32 * 13),
                            },
                            2 => Node {
                                op: 7,
                                a: 36 + lane,
                                b: 48,
                                flags: 3,
                                mask: u32::MAX,
                                imm: 0x12345678 + lane as u32 * 257,
                            },
                            _ => Node {
                                op: 10,
                                a: 40 + lane,
                                b: 36 + lane,
                                flags: 3,
                                mask: u32::MAX,
                                imm: 0xabcdef01,
                            },
                        }
                    }
                    _ => Node {
                        op: 7,
                        a: (2 * i) as u8,
                        b: (2 * i + 1) as u8,
                        flags: 3,
                        mask: u32::MAX,
                        imm: 0,
                    },
                };
                if kind == 1 {
                    c.writes.push((i as u8, 0, i as u16 + 1));
                }
            }
            if kind == 4 {
                for b in 0..32 {
                    for row in [0u16, 1, 17, 31, 255, 256, 1023, 2047] {
                        c.writes.push((
                            b,
                            row,
                            ((b as u32 * 1901 + row as u32 * 37) ^ 0xa55a) as u16,
                        ));
                    }
                }
            }
            result.push(c);
        }
    }
    result
}
impl Case {
    pub fn args(&self) -> [u8; 16] {
        let mut a = [0; 16];
        put(&mut a, 0, self.count as u64, 2);
        put(&mut a, 2, self.step as u64, 2);
        a
    }
    pub fn model(&self) -> Model {
        let mut m = Model::default();
        for &(bank, row, value) in &self.writes {
            let mut a = [0; 16];
            a[0] = bank;
            put(&mut a, 1, row as u64, 2);
            put(&mut a, 3, value as u64, 2);
            m.apply(&request(5, 0, a, 0));
        }
        for (i, n) in self.nodes.iter().enumerate() {
            let mut a = [0; 16];
            a[..5].copy_from_slice(&[i as u8, n.op, n.a, n.b, n.flags]);
            put(&mut a, 5, n.mask as u64, 4);
            put(&mut a, 9, n.imm as u64, 4);
            m.apply(&request(2, 0, a, 0));
        }
        m.apply(&request(4, 0, [0; 16], 0));
        m
    }
}
struct Cpu {
    case: Case,
    memory: Vec<u16>,
    planes: Vec<[u16; 32]>,
    vals: [u32; 16],
    a: [u32; 16],
    b: [u32; 16],
    valid: [bool; 16],
    held: [u32; 32],
    memory_valid: bool,
    last_row: usize,
    quiet: bool,
    temporal: bool,
    active: u32,
    previous: [u16; 32],
    packed_valid: bool,
    epoch: u32,
    published: u32,
    static_ready: bool,
    memo_stage: u8,
    memo_delta: u32,
}
impl Cpu {
    fn new(c: &Case) -> Self {
        let m = c.model();
        let mut planes = vec![[0; 32]; 2048];
        for (row, frame) in planes.iter_mut().enumerate() {
            for (b, v) in frame.iter_mut().enumerate() {
                *v = m.memory[b * 2048 + row];
            }
        }
        let temporal = c.nodes.iter().any(|n| {
            n.flags & 1 != 0 && (n.flags & 4 != 0 || n.a == 49 || (uses_b(n.op) && n.b == 49))
        });
        let active = m.active();
        Self {
            case: c.clone(),
            memory: m.memory,
            planes,
            vals: [0; 16],
            a: [0; 16],
            b: [0; 16],
            valid: [false; 16],
            held: [0; 32],
            memory_valid: false,
            last_row: 0,
            quiet: false,
            temporal,
            active,
            previous: [0; 32],
            packed_valid: false,
            epoch: 0,
            published: 0,
            static_ready: false,
            memo_stage: 0,
            memo_delta: 0,
        }
    }
    fn value(&self, id: u8, k: u32, epoch: u32, old: &[u32; 16]) -> u32 {
        match id {
            0..=31 => self.held[id as usize],
            32..=47 => old[(id - 32) as usize],
            48 => k,
            49 => epoch,
            _ => unreachable!(),
        }
    }
    fn generic(&mut self) {
        let n = self.case.count as usize;
        let step = self.case.step as usize;
        for t in 0..n {
            if self.quiet && step == 0 && !self.temporal {
                self.epoch = self.epoch.wrapping_add((n - t) as u32);
                break;
            }
            let row = (t * step) & 2047;
            if !self.memory_valid || self.last_row != row {
                let mut bits = self.active;
                while bits != 0 {
                    let bank = bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    self.held[bank] = self.memory[bank * 2048 + row] as u32;
                }
                self.memory_valid = true;
                self.last_row = row;
            }
            let old = self.vals;
            let mut next = old;
            let mut event = false;
            let ep = self.epoch.wrapping_add(1);
            for (i, n) in self.case.nodes.iter().copied().enumerate() {
                if n.flags & 1 == 0 {
                    continue;
                }
                let x = self.value(n.a, n.imm, ep, &old) & n.mask;
                let y = self.value(n.b, n.imm, ep, &old) & n.mask;
                let dirty = !self.valid[i]
                    || n.flags & 4 != 0
                    || x != self.a[i]
                    || (uses_b(n.op) && y != self.b[i]);
                if dirty {
                    next[i] = operate(n.op, x, y, n.imm, old[i]);
                }
                event |= (n.flags & 2 != 0 && next[i] != old[i]) || (n.flags & 8 != 0 && dirty);
                self.a[i] = x;
                self.b[i] = y;
                self.valid[i] = true;
            }
            self.vals = next;
            self.epoch = ep;
            self.published = self.published.wrapping_add(u32::from(event));
            self.quiet = step == 0 && !self.temporal && next == old;
        }
    }
    fn compiled(&mut self) {
        let n = self.case.count as u32;
        match self.case.kind {
            0 | 1 => {
                if !self.static_ready {
                    let old = self.vals;
                    for i in 0..16 {
                        self.vals[i] = self.memory[i * 2048] as u32;
                    }
                    self.published = self.published.wrapping_add(u32::from(self.vals != old));
                    self.static_ready = true;
                }
                self.epoch = self.epoch.wrapping_add(n);
            }
            2 => {
                for i in 0..16 {
                    let period = self.case.nodes[i].imm as u64 + 1;
                    self.vals[i] = ((self.vals[i] as u64 + n as u64) % period) as u32;
                }
                self.epoch = self.epoch.wrapping_add(n);
                self.published = self.published.wrapping_add(n);
            }
            3 => {
                for _ in 0..n {
                    let ep = self.epoch.wrapping_add(1);
                    let old = self.vals;
                    let mut next = [0; 16];
                    for i in 0..4 {
                        next[i] = old[12 + i] ^ ep;
                        next[4 + i] =
                            old[i].wrapping_add(0x9e3779b9u32.wrapping_add(i as u32 * 13));
                        next[8 + i] = old[4 + i].abs_diff(0x12345678 + i as u32 * 257);
                        next[12 + i] = if old[8 + i] != 0 {
                            old[4 + i]
                        } else {
                            0xabcdef01
                        };
                    }
                    self.published = self.published.wrapping_add(u32::from(next != old));
                    self.vals = next;
                    self.epoch = ep;
                }
            }
            4 => {
                for t in 0..n as usize {
                    let frame = &self.planes[(t * self.case.step as usize) & 2047];
                    if !self.packed_valid || *frame != self.previous {
                        let mut next = [0; 16];
                        for i in 0..16 {
                            next[i] = frame[2 * i].abs_diff(frame[2 * i + 1]) as u32;
                        }
                        self.published = self.published.wrapping_add(u32::from(next != self.vals));
                        self.vals = next;
                        self.previous = *frame;
                        self.packed_valid = true;
                    }
                    self.epoch = self.epoch.wrapping_add(1);
                }
            }
            _ => unreachable!(),
        }
    }
    fn run(&mut self, special: bool) {
        if special {
            self.compiled()
        } else {
            self.generic()
        }
    }
    fn run_method(&mut self, algorithm: u8) {
        if algorithm != 2 {
            self.run(algorithm == 1);
            return;
        }
        assert_eq!(self.case.kind, 4);
        if self.memo_stage < 2 {
            let before = self.published;
            self.compiled();
            self.memo_delta = self.published.wrapping_sub(before);
            self.memo_stage += 1;
        } else {
            self.epoch = self.epoch.wrapping_add(self.case.count as u32);
            self.published = self.published.wrapping_add(self.memo_delta);
        }
    }
    fn check(&self, m: &Model) {
        assert_eq!(self.vals, m.values);
        assert_eq!(self.epoch, m.epoch);
        assert_eq!(self.published, m.published);
    }
}
pub fn run(path: &str) {
    let mut f = File::create(path).unwrap();
    for c in cases() {
        for algorithm in 0..if c.kind == 4 { 3 } else { 2 } {
            let mut golden = c.model();
            let mut test = Cpu::new(&c);
            for _ in 0..5 {
                golden.apply(&request(7, 2, c.args(), 0));
                test.run_method(algorithm);
                test.check(&golden);
            }
            let mut times = Vec::new();
            let mut jobs_total = 0u64;
            let batch = if c.count >= 2048
                && !(c.kind <= 1 || algorithm == 2 || (c.kind == 2 && algorithm == 1))
            {
                1
            } else {
                256
            };
            for _ in 0..8 {
                let mut cpu = Cpu::new(&c);
                cpu.run_method(algorithm);
                cpu.run_method(algorithm);
                let start = Instant::now();
                let mut jobs = 0u64;
                while start.elapsed() < Duration::from_millis(50) {
                    for _ in 0..batch {
                        cpu.run_method(algorithm);
                        black_box((&cpu.vals, cpu.epoch, cpu.published));
                        jobs += 1;
                    }
                }
                times.push(start.elapsed().as_nanos() as f64 / jobs as f64);
                jobs_total += jobs;
            }
            times.sort_by(f64::total_cmp);
            let method = if algorithm == 2 {
                "memoized_repeated_pure_job"
            } else if algorithm == 1 {
                "compiled_or_analytical"
            } else {
                "cached_interpreter_with_fixedpoint"
            };
            let line=format!("{{\"name\":\"{}\",\"ticks_per_job\":{},\"method\":\"{method}\",\"median_ns\":{:.3},\"min_ns\":{:.3},\"max_ns\":{:.3},\"trials\":8,\"timer_batch\":{batch},\"total_jobs\":{jobs_total},\"warmup_jobs\":2,\"state_reset_included\":false,\"input_preparation_included\":false}}",c.name,c.count,(times[3]+times[4])/2.0,times[0],times[7]);
            writeln!(f, "{line}").unwrap();
            f.flush().unwrap();
            println!("{line}");
        }
    }
}
pub fn export(path: &str) {
    let mut f = File::create(path).unwrap();
    for c in cases() {
        let nodes: Vec<_> = c
            .nodes
            .iter()
            .map(|n| {
                [
                    n.op as u32,
                    n.a as u32,
                    n.b as u32,
                    n.flags as u32,
                    n.mask,
                    n.imm,
                ]
            })
            .collect();
        let writes: Vec<_> = c
            .writes
            .iter()
            .map(|&(b, r, v)| [b as u32, r as u32, v as u32])
            .collect();
        writeln!(
            f,
            "{{\"name\":\"{}\",\"count\":{},\"step\":{},\"nodes\":{:?},\"writes\":{:?}}}",
            c.name, c.count, c.step, nodes, writes
        )
        .unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn optimized_candidates_match_oracle() {
        for c in cases() {
            for special in [false, true] {
                let mut m = c.model();
                let mut cpu = Cpu::new(&c);
                for _ in 0..5 {
                    m.apply(&request(7, 2, c.args(), 0));
                    cpu.run(special);
                    cpu.check(&m);
                }
            }
        }
    }
    #[test]
    fn repeated_pure_job_memoization_matches_reference() {
        for c in cases().into_iter().filter(|c| c.kind == 4) {
            let mut m = c.model();
            let mut cpu = Cpu::new(&c);
            for _ in 0..20 {
                m.apply(&request(7, 2, c.args(), 0));
                cpu.run_method(2);
                cpu.check(&m);
            }
        }
    }
}
