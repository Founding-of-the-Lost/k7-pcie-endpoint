#[path = "bench.rs"]
pub mod bench;
#[path = "contexts.rs"]
pub mod contexts;
use std::collections::VecDeque;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Node {
    pub op: u8,
    pub a: u8,
    pub b: u8,
    pub flags: u8,
    pub mask: u32,
    pub imm: u32,
}
impl Default for Node {
    fn default() -> Self {
        Self {
            op: 1,
            a: 48,
            b: 48,
            flags: 0,
            mask: u32::MAX,
            imm: 0,
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Frame {
    pub context: u8,
    pub mask: u16,
    pub epoch: u32,
    pub generation: u32,
    pub values: [u32; 16],
}
#[derive(Clone)]
pub struct Model {
    pub nodes: [Node; 16],
    pub contexts: [contexts::ContextState; 4],
    pub next_context: u8,
    pub last_context: u8,
    shadow: [Node; 16],
    windows: [usize; 32],
    shadow_windows: [usize; 32],
    memory: Vec<u16>,
    held: [u32; 32],
    pub values: [u32; 16],
    last_a: [u32; 16],
    last_b: [u32; 16],
    valid: [bool; 16],
    pub queue: VecDeque<Frame>,
    popped: Frame,
    pub epoch: u32,
    pub generation: u32,
    pub ticks: u64,
    pub evals: u64,
    pub suppressed: u64,
    pub published: u32,
    pub stalls: u32,
    pub cycles: u64,
    pub remaining: u16,
    pub cursor: u16,
    read: u32,
    pub bulk_ticks: u64,
    pub source_skips: u32,
    memory_valid: bool,
    prefetch_valid: bool,
    prefetch_offset: usize,
    memory_offset: usize,
    quiet: bool,
    quiet_offset: usize,
}
impl Default for Model {
    fn default() -> Self {
        Self {
            nodes: [Node::default(); 16],
            contexts: [contexts::ContextState::default(); 4],
            next_context: 0,
            last_context: 0,
            shadow: [Node::default(); 16],
            windows: [0; 32],
            shadow_windows: [0; 32],
            memory: vec![0; 65536],
            held: [0; 32],
            values: [0; 16],
            last_a: [0; 16],
            last_b: [0; 16],
            valid: [false; 16],
            queue: VecDeque::new(),
            popped: Frame::default(),
            epoch: 0,
            generation: 0,
            ticks: 0,
            evals: 0,
            suppressed: 0,
            published: 0,
            stalls: 0,
            cycles: 0,
            remaining: 0,
            cursor: 0,
            read: 0,
            bulk_ticks: 0,
            source_skips: 0,
            memory_valid: false,
            prefetch_valid: false,
            prefetch_offset: 0,
            memory_offset: 0,
            quiet: false,
            quiet_offset: 0,
        }
    }
}
pub fn get(p: &[u8], o: usize, n: usize) -> u64 {
    p[o..o + n]
        .iter()
        .enumerate()
        .fold(0, |v, (i, &b)| v | ((b as u64) << (8 * i)))
}
pub fn put(p: &mut [u8], o: usize, v: u64, n: usize) {
    for i in 0..n {
        p[o + i] = (v >> (8 * i)) as u8;
    }
}
pub fn crc(data: &[u8]) -> u16 {
    let mut c = 0xffffu16;
    for &b in data {
        c ^= (b as u16) << 8;
        for _ in 0..8 {
            c = if c & 0x8000 != 0 {
                (c << 1) ^ 0x1021
            } else {
                c << 1
            };
        }
    }
    c
}
pub fn request(op: u8, flags: u8, args: [u8; 16], seq: u8) -> [u8; 24] {
    let mut p = [0; 24];
    p[..6].copy_from_slice(&[0xa5, 0x5a, 10, op, seq, flags]);
    p[6..22].copy_from_slice(&args);
    let c = crc(&p[2..22]);
    put(&mut p, 22, c as u64, 2);
    p
}
impl Model {
    pub fn active(&self) -> u32 {
        let mut m = 0;
        for n in self.nodes {
            if n.flags & 1 != 0 {
                if n.a < 32 {
                    m |= 1 << n.a;
                }
                if uses_b(n.op) && n.b < 32 {
                    m |= 1 << n.b;
                }
            }
        }
        m
    }
    fn source(&self, r: u8, k: u32) -> u32 {
        match r {
            0..=31 => self.held[r as usize],
            32..=47 => self.values[(r - 32) as usize],
            48 => k,
            49 => self.epoch.wrapping_add(1),
            _ => unreachable!(),
        }
    }
    fn legal(op: u8, f: u8, a: &[u8; 16]) -> bool {
        let zero = f == 0;
        match op {
            0 | 1 | 4 | 8 => zero && a.iter().all(|&b| b == 0),
            2 => {
                zero && a[0] < 16
                    && (1..=15).contains(&a[1])
                    && a[2] <= 49
                    && a[3] <= 49
                    && a[4] < 16
                    && a[13..].iter().all(|&b| b == 0)
                    && (a[1] != 15 || a[4] & 4 != 0)
            }
            3 | 6 => zero && a[0] < 32 && get(a, 1, 2) < 2048 && a[3..].iter().all(|&b| b == 0),
            5 => zero && a[0] < 32 && get(a, 1, 2) < 2048 && a[5..].iter().all(|&b| b == 0),
            7 => {
                f < 32
                    && f & 12 != 12
                    && get(a, 0, 2) != 0
                    && get(a, 2, 2) < 2048
                    && a[8] < 16
                    && get(a, 9, 2) < 2048
                    && a[11..].iter().all(|&b| b == 0)
            }
            9 => zero && a[0] < 16 && a[1..].iter().all(|&b| b == 0),
            10 | 11 => {
                f < 4
                    && get(a, 0, 2) != 0
                    && get(a, 2, 2) < 2048
                    && get(a, 4, 2) < 2048
                    && a[6] < 4
                    && a[7..].iter().all(|&b| b == 0)
            }
            12 => zero && a[0] < 4 && a[1] < 16 && a[2..].iter().all(|&b| b == 0),
            13 => zero && a[0] < 4 && a[1..].iter().all(|&b| b == 0),
            14 => zero && a.iter().all(|&b| b == 0),
            15 => zero && a[4..].iter().all(|&b| b == 0),
            _ => false,
        }
    }
    pub fn apply(&mut self, p: &[u8; 24]) -> [u8; 160] {
        let mut status = 0;
        if crc(&p[2..22]) != get(p, 22, 2) as u16 {
            status = 1;
        } else if p[2] != 10 {
            status = 2;
        } else {
            let op = p[3];
            let f = p[5];
            let a: &[u8; 16] = p[6..22].try_into().unwrap();
            if !Self::legal(op, f, a) {
                status = 2;
            } else {
                match op {
                    0 => {}
                    1 => *self = Self::default(),
                    2 => {
                        self.shadow[a[0] as usize] = Node {
                            op: a[1],
                            a: a[2],
                            b: a[3],
                            flags: a[4],
                            mask: get(a, 5, 4) as u32,
                            imm: get(a, 9, 4) as u32,
                        };
                    }
                    3 => self.shadow_windows[a[0] as usize] = get(a, 1, 2) as usize,
                    4 => {
                        self.invalidate_contexts();
                        self.nodes = self.shadow;
                        self.windows = self.shadow_windows;
                        self.generation = self.generation.wrapping_add(1);
                        self.valid.fill(false);
                        self.memory_valid = false;
                        self.prefetch_valid = false;
                        self.quiet = false;
                    }
                    5 => {
                        self.memory_valid = false;
                        self.prefetch_valid = false;
                        self.quiet = false;
                        self.memory[a[0] as usize * 2048 + get(a, 1, 2) as usize] =
                            get(a, 3, 2) as u16
                    }
                    6 => {
                        self.prefetch_valid = false;
                        self.read = self.memory[a[0] as usize * 2048 + get(a, 1, 2) as usize] as u32
                    }
                    7 => {
                        if self.queue.len() == 16 && f & 2 == 0 {
                            self.stalls += 1;
                            status = 5;
                        } else {
                            self.remaining = get(a, 0, 2) as u16;
                            let step = get(a, 2, 2) as usize;
                            let seed = get(a, 4, 4) as u32;
                            let shift = a[8];
                            let mut offset = get(a, 9, 2) as usize;
                            self.cursor = offset as u16;
                            let mut bulk_phase = false;
                            while self.remaining > 0 {
                                let cached_next = f & 28 == 0
                                    && self.prefetch_valid
                                    && self.prefetch_offset == offset;
                                let reuse = f & 28 == 0
                                    && (self.active() == 0
                                        || (self.memory_valid && self.memory_offset == offset)
                                        || cached_next);
                                if cached_next {
                                    self.memory_valid = true;
                                    self.memory_offset = offset;
                                }
                                let bulk = f & 29 == 0
                                    && step == 0
                                    && self.quiet
                                    && self.quiet_offset == offset
                                    && reuse;
                                if !reuse {
                                    self.quiet = false;
                                }
                                if bulk && !bulk_phase {
                                    self.cycles += 1;
                                    bulk_phase = true;
                                }
                                let prior_values = self.values;
                                let before_evals = self.evals;
                                let ep = self.epoch.wrapping_add(1);
                                let active = self.active();
                                for bank in 0..32 {
                                    if f & 4 != 0 || (f & 8 != 0 && ep & 31 == bank as u32) {
                                        self.held[bank] = seed
                                            .wrapping_add(bank as u32 * 257)
                                            .wrapping_add(ep >> shift)
                                            & 65535;
                                    } else if f & 8 == 0 && active & (1 << bank) != 0 {
                                        self.held[bank] = self.memory
                                            [bank * 2048 + ((self.windows[bank] + offset) & 2047)]
                                            as u32;
                                    }
                                }
                                if !reuse {
                                    if f & 12 == 0 {
                                        self.memory_valid = true;
                                        self.memory_offset = offset;
                                    } else {
                                        self.memory_valid = false;
                                    }
                                }
                                let mut next = self.values;
                                let mut event = 0;
                                for (i, n) in self.nodes.iter().copied().enumerate() {
                                    if n.flags & 1 == 0 {
                                        continue;
                                    }
                                    let x = self.source(n.a, n.imm) & n.mask;
                                    let y = self.source(n.b, n.imm) & n.mask;
                                    let dirty = !self.valid[i]
                                        || n.flags & 4 != 0
                                        || x != self.last_a[i]
                                        || (uses_b(n.op) && y != self.last_b[i]);
                                    if !dirty {
                                        self.suppressed += 1;
                                    }
                                    if dirty || f & 1 != 0 {
                                        self.evals += 1;
                                        next[i] = if n.op == 12 && !dirty {
                                            self.values[i]
                                        } else {
                                            operate(n.op, x, y, n.imm, self.values[i])
                                        };
                                    }
                                    if (n.flags & 2 != 0 && next[i] != self.values[i])
                                        || (n.flags & 8 != 0 && dirty)
                                    {
                                        event |= 1 << i;
                                    }
                                    self.last_a[i] = x;
                                    self.last_b[i] = y;
                                    self.valid[i] = true;
                                }
                                self.values = next;
                                self.epoch = ep;
                                self.ticks += 1;
                                if bulk_phase {
                                    assert_eq!(next, prior_values);
                                    assert_eq!(event, 0);
                                    assert_eq!(self.evals, before_evals);
                                    self.bulk_ticks += 1;
                                    self.source_skips = self.source_skips.wrapping_add(1);
                                } else {
                                    self.cycles += if f & 16 != 0 {
                                        6
                                    } else {
                                        (if reuse { 4 } else { 6 })
                                            - u64::from(self.evals == before_evals)
                                    };
                                    if reuse {
                                        self.source_skips = self.source_skips.wrapping_add(1);
                                    }
                                }
                                let temporal = self.nodes.iter().any(|n| {
                                    n.flags & 1 != 0
                                        && (n.flags & 4 != 0
                                            || n.a == 49
                                            || (uses_b(n.op) && n.b == 49))
                                });
                                self.quiet =
                                    f & 12 == 0 && step == 0 && !temporal && next == prior_values;
                                self.quiet_offset = offset;
                                if event != 0 {
                                    self.published += 1;
                                    if f & 2 == 0 {
                                        self.queue.push_back(Frame {
                                            context: 4,
                                            mask: event,
                                            epoch: ep,
                                            generation: self.generation,
                                            values: next,
                                        });
                                    }
                                }
                                self.remaining -= 1;
                                offset = (offset + step) & 2047;
                                self.cursor = offset as u16;
                                // BRAM output retains the next row across a queue stop.
                                // Committed held values stay at the current logical row,
                                // preserving sparse-synthetic mode transition semantics.
                                self.prefetch_valid =
                                    self.remaining > 0 && f & 28 == 0 && active != 0 && step != 0;
                                if self.prefetch_valid {
                                    self.prefetch_offset = offset;
                                }
                                if self.remaining > 0 && self.queue.len() == 16 && f & 2 == 0 {
                                    self.stalls += 1;
                                    status = 5;
                                    break;
                                }
                            }
                        }
                    }
                    8 => {
                        if let Some(frame) = self.queue.pop_front() {
                            self.popped = frame;
                        } else {
                            status = 6;
                        }
                    }
                    9 => self.read = self.values[a[0] as usize],
                    10 | 11 => status = self.run_contexts(op, f, a),
                    12 => {
                        self.last_context = a[0];
                        self.read = self.contexts[a[0] as usize].values[a[1] as usize];
                    }
                    13 => {
                        self.last_context = a[0];
                        self.read = self.contexts[a[0] as usize].epoch;
                    }
                    14 => {
                        if !self.queue.is_empty() {
                            status = 3;
                        } else {
                            self.contexts = [contexts::ContextState::default(); 4];
                            self.next_context = 0;
                            self.last_context = 0;
                            self.generation = self.generation.wrapping_add(1);
                            self.valid.fill(false);
                            self.memory_valid = false;
                            self.prefetch_valid = false;
                            self.quiet = false;
                        }
                    }
                    15 => {
                        let seed = get(a, 0, 2) as u16;
                        let stride = get(a, 2, 2) as u16;
                        for bank in 0..32 {
                            for row in 0..2048 {
                                self.memory[bank * 2048 + row] = seed
                                    .wrapping_add((row as u16).wrapping_mul(stride))
                                    ^ ((bank as u16).wrapping_mul(1237));
                            }
                        }
                        self.memory_valid = false;
                        self.prefetch_valid = false;
                        self.quiet = false;
                    }
                    _ => unreachable!(),
                }
            }
        }
        self.snapshot(p[4], p[3], status)
    }
    pub fn snapshot(&self, seq: u8, op: u8, status: u8) -> [u8; 160] {
        let mut q = [0; 160];
        q[..8].copy_from_slice(&[b'M', b'C', b'N', b'8', seq, op, status, 10]);
        for (o, v, n) in [
            (8, self.epoch as u64, 4),
            (12, self.generation as u64, 4),
            (16, self.ticks, 8),
            (24, self.evals, 8),
            (32, self.suppressed, 8),
            (40, self.published as u64, 4),
            (44, self.queue.len() as u64, 1),
            (45, self.popped.mask as u64, 2),
            (47, self.popped.epoch as u64, 4),
            (51, self.popped.generation as u64, 4),
            (119, self.read as u64, 4),
            (123, self.cycles, 8),
            (131, self.stalls as u64, 4),
            (135, self.active() as u64, 4),
            (139, self.remaining as u64, 2),
            (141, self.cursor as u64, 2),
            (143, self.bulk_ticks, 8),
            (151, self.source_skips as u64, 4),
            (155, self.popped.context as u64, 1),
            (156, self.next_context as u64, 1),
            (157, self.last_context as u64, 1),
        ] {
            put(&mut q, o, v, n);
        }
        for (i, &v) in self.popped.values.iter().enumerate() {
            put(&mut q, 55 + i * 4, v as u64, 4);
        }
        let c = crc(&q[..158]);
        put(&mut q, 158, c as u64, 2);
        q
    }
}
fn uses_b(c: u8) -> bool {
    !matches!(c, 1 | 11 | 12 | 15)
}
fn operate(c: u8, x: u32, y: u32, k: u32, p: u32) -> u32 {
    match c {
        1 => x,
        2 => x & y,
        3 => x | y,
        4 => x ^ y,
        5 => x.wrapping_add(y),
        6 => x.wrapping_sub(y),
        7 => x.abs_diff(y),
        8 => u32::from(x == y),
        9 => u32::from(x > y),
        10 => {
            if x != 0 {
                y
            } else {
                k
            }
        }
        11 => x & k,
        12 => p.wrapping_add(x),
        13 => x.min(y),
        14 => x.max(y),
        15 => {
            if p >= k {
                0
            } else {
                p.wrapping_add(1)
            }
        }
        _ => unreachable!(),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn crc_standard() {
        assert_eq!(crc(b"123456789"), 0x29b1);
    }
    #[test]
    fn operators_edges() {
        assert_eq!(operate(5, u32::MAX, 1, 0, 0), 0);
        assert_eq!(operate(6, 0, 1, 0, 0), u32::MAX);
        assert_eq!(operate(7, 0, u32::MAX, 0, 0), u32::MAX);
        assert_eq!(operate(15, 0, 0, 3, 3), 0);
    }
    #[test]
    fn cached_and_full_accumulator_semantics() {
        let mut a = Model::default();
        a.nodes[0] = Node {
            op: 12,
            a: 48,
            b: 48,
            flags: 3,
            mask: u32::MAX,
            imm: 7,
        };
        let mut b = a.clone();
        let mut args = [0; 16];
        put(&mut args, 0, 10, 2);
        a.apply(&request(7, 2, args, 0));
        b.apply(&request(7, 3, args, 0));
        assert_eq!(a.values, b.values);
        assert_eq!(a.values[0], 7);
        assert_eq!(a.evals, 1);
        assert_eq!(b.evals, 10);
    }
    #[test]
    fn delayed_feedback_and_queue_backpressure() {
        let mut m = Model::default();
        m.nodes[0] = Node {
            op: 5,
            a: 32,
            b: 48,
            flags: 3,
            mask: u32::MAX,
            imm: 1,
        };
        let mut a = [0; 16];
        put(&mut a, 0, 100, 2);
        let q = m.apply(&request(7, 0, a, 0));
        assert_eq!(q[6], 5);
        assert_eq!(m.ticks, 16);
        assert_eq!(m.remaining, 84);
        assert_eq!(m.queue.len(), 16);
        let before = m.values;
        assert_eq!(m.apply(&request(7, 0, a, 0))[6], 5);
        assert_eq!(m.values, before);
    }
    #[test]
    fn commit_invalidates_unchanged_operands() {
        let mut m = Model::default();
        m.shadow[0] = Node {
            op: 1,
            a: 48,
            b: 48,
            flags: 3,
            mask: u32::MAX,
            imm: 9,
        };
        m.apply(&request(4, 0, [0; 16], 0));
        let mut a = [0; 16];
        a[0] = 1;
        m.apply(&request(7, 2, a, 0));
        assert_eq!(m.values[0], 9);
        m.shadow[0].op = 8;
        m.apply(&request(4, 0, [0; 16], 0));
        m.apply(&request(7, 2, a, 0));
        assert_eq!(m.values[0], 1);
    }
    #[test]
    fn invalid_descriptor_cannot_mutate_shadow() {
        let mut m = Model::default();
        let before = m.shadow;
        let mut a = [0; 16];
        a[1] = 15;
        assert_eq!(m.apply(&request(2, 0, a, 0))[6], 2);
        assert_eq!(m.shadow, before);
    }
    #[test]
    fn backpressure_resume_preserves_source_cursor() {
        let mut base = Model::default();
        for row in 0..2048 {
            base.memory[row] = row as u16;
        }
        base.nodes[0] = Node {
            op: 1,
            a: 0,
            b: 48,
            flags: 3,
            mask: u32::MAX,
            imm: 0,
        };
        base.nodes[1] = Node {
            op: 15,
            a: 48,
            b: 48,
            flags: 7,
            mask: u32::MAX,
            imm: 31,
        };
        let mut expected = base.clone();
        let mut args = [0; 16];
        put(&mut args, 0, 100, 2);
        put(&mut args, 2, 17, 2);
        put(&mut args, 9, 2040, 2);
        expected.apply(&request(7, 2, args, 0));
        let mut left = 100;
        let mut cursor = 2040;
        let mut delivered = Vec::new();
        while left > 0 {
            put(&mut args, 0, left, 2);
            put(&mut args, 9, cursor, 2);
            let before = base.ticks;
            let q = base.apply(&request(7, 0, args, 0));
            assert!(q[6] == 0 || q[6] == 5);
            let done = base.ticks - before;
            assert!(done > 0);
            left -= done;
            cursor = get(&q, 141, 2);
            while !base.queue.is_empty() {
                let q = base.apply(&request(8, 0, [0; 16], 0));
                let epoch = get(&q, 47, 4);
                assert_eq!(get(&q, 55, 4), (2040 + (epoch - 1) * 17) & 2047);
                delivered.push(epoch);
            }
        }
        assert_eq!(delivered, (1..=100).collect::<Vec<_>>());
        assert_eq!(base.values, expected.values);
        assert_eq!(base.evals, expected.evals);
        assert_eq!(base.cursor, expected.cursor);
        assert_eq!(base.ticks, 100);
    }
    #[test]
    fn real_cycle_savings_preserve_legacy_results() {
        for (node, step, mode) in [
            (
                Node {
                    op: 1,
                    a: 48,
                    b: 48,
                    flags: 3,
                    mask: u32::MAX,
                    imm: 9,
                },
                0,
                2,
            ),
            (
                Node {
                    op: 15,
                    a: 48,
                    b: 48,
                    flags: 7,
                    mask: u32::MAX,
                    imm: 31,
                },
                0,
                2,
            ),
            (
                Node {
                    op: 1,
                    a: 0,
                    b: 48,
                    flags: 3,
                    mask: 0,
                    imm: 0,
                },
                1,
                2,
            ),
            (
                Node {
                    op: 1,
                    a: 49,
                    b: 48,
                    flags: 3,
                    mask: 0,
                    imm: 0,
                },
                0,
                2,
            ),
        ] {
            let mut f = Model::default();
            let mut c = [0; 16];
            c[..5].copy_from_slice(&[0, node.op, node.a, node.b, node.flags]);
            put(&mut c, 5, node.mask as u64, 4);
            put(&mut c, 9, node.imm as u64, 4);
            f.apply(&request(2, 0, c, 0));
            f.apply(&request(4, 0, [0; 16], 0));
            let mut slow = f.clone();
            let mut a = [0; 16];
            put(&mut a, 0, 257, 2);
            put(&mut a, 2, step, 2);
            let qf = f.apply(&request(7, mode, a, 0));
            let qs = slow.apply(&request(7, mode | 16, a, 0));
            assert_eq!(qf[8..123], qs[8..123]);
            assert_eq!(qf[131..143], qs[131..143]);
            assert!(f.cycles < slow.cycles);
            assert_eq!(slow.cycles, 257 * 6);
        }
    }
    #[test]
    fn writes_modes_offsets_and_commit_invalidate_reuse() {
        let mut m = Model::default();
        let mut c = [0; 16];
        c[..5].copy_from_slice(&[0, 1, 0, 48, 3]);
        put(&mut c, 5, u32::MAX as u64, 4);
        m.apply(&request(2, 0, c, 0));
        m.apply(&request(4, 0, [0; 16], 0));
        let mut a = [0; 16];
        put(&mut a, 0, 100, 2);
        m.apply(&request(7, 2, a, 0));
        assert!(m.bulk_ticks > 0);
        let mut w = [0; 16];
        put(&mut w, 3, 77, 2);
        m.apply(&request(5, 0, w, 0));
        m.apply(&request(7, 2, a, 0));
        assert_eq!(m.values[0], 77);
        m.apply(&request(7, 6, a, 0));
        m.apply(&request(7, 2, a, 0));
        assert_eq!(m.values[0], 77);
        put(&mut a, 9, 1, 2);
        m.apply(&request(7, 2, a, 0));
        assert_eq!(m.values[0], 0);
        m.apply(&request(4, 0, [0; 16], 0));
        m.apply(&request(7, 2, a, 0));
        assert_eq!(m.values[0], 0);
    }
}
