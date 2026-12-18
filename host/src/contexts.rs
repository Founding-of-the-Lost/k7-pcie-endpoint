use super::{get, operate, uses_b, Frame, Model};
use std::collections::VecDeque;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ContextState {
    pub values: [u32; 16],
    pub epoch: u32,
    last_a: [u32; 16],
    last_b: [u32; 16],
    valid: [bool; 16],
}
impl Model {
    pub(super) fn invalidate_contexts(&mut self) {
        for c in &mut self.contexts {
            c.valid.fill(false);
        }
    }
    fn context_tick(&mut self, id: usize, row: usize, flags: u8) {
        let old = self.contexts[id];
        let mut next = old;
        let mut emit = 0;
        for (i, n) in self.nodes.iter().copied().enumerate() {
            if n.flags & 1 == 0 {
                continue;
            }
            let source = |r: u8| match r {
                0..=31 => {
                    self.memory[r as usize * 2048 + ((self.windows[r as usize] + row) & 2047)]
                        as u32
                }
                32..=47 => old.values[(r - 32) as usize],
                48 => n.imm,
                49 => old.epoch.wrapping_add(1),
                _ => unreachable!(),
            };
            let x = source(n.a) & n.mask;
            let y = source(n.b) & n.mask;
            let dirty = !old.valid[i]
                || n.flags & 4 != 0
                || x != old.last_a[i]
                || (uses_b(n.op) && y != old.last_b[i]);
            if !dirty {
                self.suppressed += 1;
            }
            if dirty || flags & 1 != 0 {
                self.evals += 1;
                next.values[i] = if n.op == 12 && !dirty {
                    old.values[i]
                } else {
                    operate(n.op, x, y, n.imm, old.values[i])
                };
            }
            if (n.flags & 2 != 0 && next.values[i] != old.values[i]) || (n.flags & 8 != 0 && dirty)
            {
                emit |= 1 << i;
            }
            next.last_a[i] = x;
            next.last_b[i] = y;
            next.valid[i] = true;
        }
        next.epoch = old.epoch.wrapping_add(1);
        self.contexts[id] = next;
        self.ticks += 1;
        self.epoch = self.epoch.wrapping_add(1);
        if emit != 0 {
            self.published = self.published.wrapping_add(1);
            if flags & 2 == 0 {
                self.queue.push_back(Frame {
                    context: id as u8,
                    mask: emit,
                    epoch: next.epoch,
                    generation: self.generation,
                    values: next.values,
                });
            }
        }
    }
    // Independent token scheduler: transactions calculate at retirement in issue order,
    // rather than mirroring RTL operand/dirty/ALU registers. Four contexts prevent RAW hazards.
    pub(super) fn run_contexts(&mut self, op: u8, flags: u8, args: &[u8; 16]) -> u8 {
        if self.queue.len() == 16 && flags & 2 == 0 {
            self.stalls += 1;
            return 5;
        }
        self.remaining = get(args, 0, 2) as u16;
        self.cursor = get(args, 4, 2) as u16;
        self.next_context = args[6];
        self.prefetch_valid = false;
        self.quiet = false;
        let step = get(args, 2, 2) as u16;
        let mut unissued = self.remaining;
        let mut flight = VecDeque::<(u64, usize, usize)>::new();
        let mut clock = 0u64;
        let mut gap = 0u8;
        loop {
            clock += 1;
            self.cycles += 1;
            let issue = unissued != 0
                && (op == 10 || gap == 0)
                && (flags & 2 != 0 || self.queue.len() + flight.len() < 16);
            if let Some(&(due, _, _)) = flight.front() {
                if due == clock {
                    let (_, context, row) = flight.pop_front().unwrap();
                    self.context_tick(context, row, flags);
                    self.remaining -= 1;
                }
            }
            gap = gap.saturating_sub(1);
            if issue {
                flight.push_back((clock + 4, self.next_context as usize, self.cursor as usize));
                self.next_context = (self.next_context + 1) & 3;
                self.cursor = self.cursor.wrapping_add(step) & 2047;
                unissued -= 1;
                if op == 11 {
                    gap = 3;
                }
            }
            if self.remaining == 0 {
                assert!(flight.is_empty());
                return 0;
            }
            if flight.is_empty() && self.queue.len() == 16 && flags & 2 == 0 {
                self.stalls += 1;
                return 5;
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{put, request, Node};
    fn setup() -> Model {
        let mut m = Model::default();
        for (i, n) in m.shadow.iter_mut().enumerate() {
            *n = Node {
                op: 5,
                a: 49,
                b: 32 + ((i + 15) % 16) as u8,
                flags: 3,
                mask: u32::MAX,
                imm: 0,
            };
        }
        m.apply(&request(4, 0, [0; 16], 0));
        m
    }
    fn run(m: &mut Model, op: u8, count: u16, flags: u8) {
        let mut a = [0; 16];
        put(&mut a, 0, count as u64, 2);
        put(&mut a, 2, 17, 2);
        m.apply(&request(op, flags, a, 0));
    }
    #[test]
    fn independent_feedback_matches_four_clock_control() {
        for count in [1, 2, 3, 4, 5, 16, 1024, 65535] {
            let mut fast = setup();
            let mut slow = fast.clone();
            run(&mut fast, 10, count, 2);
            run(&mut slow, 11, count, 2);
            assert_eq!(fast.contexts, slow.contexts);
            assert_eq!(fast.cycles, count as u64 + 4);
            assert_eq!(slow.cycles, 4 * count as u64 + 1);
            assert_eq!(fast.evals, slow.evals);
            assert_eq!(fast.published, slow.published);
        }
    }
    #[test]
    fn context_feedback_has_local_epochs() {
        let mut m = setup();
        run(&mut m, 10, 8, 2);
        for c in &m.contexts {
            assert_eq!(c.epoch, 2);
            assert!(c.values.iter().all(|&x| x == 3));
        }
    }
    #[test]
    fn full_queue_reserves_and_drains_all_inflight() {
        let mut m = setup();
        run(&mut m, 10, 37, 0);
        assert_eq!(m.ticks, 16);
        assert_eq!(m.remaining, 21);
        assert_eq!(m.queue.len(), 16);
        assert_eq!(m.cursor, 272);
        assert_eq!(m.next_context, 0);
        let frames: Vec<_> = m.queue.iter().map(|f| (f.context, f.epoch)).collect();
        for (i, (c, e)) in frames.into_iter().enumerate() {
            assert_eq!((c, e), ((i % 4) as u8, (i / 4 + 1) as u32));
        }
        let state = m.clone();
        assert_eq!(m.apply(&request(14, 0, [0; 16], 0))[6], 3);
        assert_eq!(m.contexts, state.contexts);
        assert_eq!(m.generation, state.generation);
    }
    #[test]
    fn contexts_reset_is_explicit_activation() {
        let mut m = setup();
        run(&mut m, 10, 33, 2);
        let generation = m.generation;
        let cycles = m.cycles;
        m.apply(&request(14, 0, [0; 16], 0));
        assert_eq!(m.contexts, [ContextState::default(); 4]);
        assert_eq!(m.generation, generation + 1);
        assert_eq!(m.cycles, cycles);
    }
    fn memory_graph() -> Model {
        let mut m = Model::default();
        let mut a = [0; 16];
        put(&mut a, 0, 65521, 2);
        put(&mut a, 2, 137, 2);
        m.apply(&request(15, 0, a, 0));
        for (i, n) in m.shadow.iter_mut().enumerate() {
            *n = Node {
                op: 1 + (i % 15) as u8,
                a: i as u8,
                b: 32 + ((i + 15) % 16) as u8,
                flags: 7,
                mask: if i % 2 == 0 { u32::MAX } else { 0x00ffffff },
                imm: 31 + i as u32 * 257,
            };
        }
        m.apply(&request(4, 0, [0; 16], 0));
        m
    }
    #[test]
    fn interleaving_matches_four_isolated_legacy_graphs() {
        for count in [1u16, 4, 5, 257] {
            let original = memory_graph();
            let mut interleaved = original.clone();
            let mut a = [0; 16];
            put(&mut a, 0, count as u64, 2);
            put(&mut a, 2, 17, 2);
            put(&mut a, 4, 2030, 2);
            a[6] = 3;
            interleaved.apply(&request(10, 3, a, 0));
            let (mut evals, mut suppressed, mut published) = (0, 0, 0);
            for relative in 0..4 {
                let mut scalar = original.clone();
                let n = (count as usize + 3 - relative) / 4;
                if n > 0 {
                    let mut a = [0; 16];
                    put(&mut a, 0, n as u64, 2);
                    put(&mut a, 2, 68, 2);
                    put(&mut a, 9, ((2030 + relative * 17) & 2047) as u64, 2);
                    scalar.apply(&request(7, 3, a, 0));
                }
                let context = (relative + 3) & 3;
                assert_eq!(interleaved.contexts[context].values, scalar.values);
                assert_eq!(interleaved.contexts[context].epoch, scalar.epoch);
                evals += scalar.evals;
                suppressed += scalar.suppressed;
                published += scalar.published;
            }
            assert_eq!(
                (
                    interleaved.evals,
                    interleaved.suppressed,
                    interleaved.published
                ),
                (evals, suppressed, published)
            );
        }
    }
    #[test]
    fn lossless_interleaving_trace_matches_isolated_scalar_traces() {
        let mut original = memory_graph();
        for (i, n) in original.shadow.iter_mut().enumerate() {
            *n = Node {
                op: 5,
                a: if i == 15 { 49 } else { i as u8 },
                b: 32 + ((i + 15) % 16) as u8,
                flags: 3,
                mask: u32::MAX,
                imm: 0,
            };
        }
        original.apply(&request(4, 0, [0; 16], 0));
        let mut fast = original.clone();
        let mut scalar = vec![original; 4];
        let mut expected = Vec::new();
        for index in 0..137usize {
            let context = (index + 3) & 3;
            let m = &mut scalar[context];
            let mut a = [0; 16];
            put(&mut a, 0, 1, 2);
            put(&mut a, 9, ((2030 + index * 17) & 2047) as u64, 2);
            m.apply(&request(7, 0, a, 0));
            while !m.queue.is_empty() {
                m.apply(&request(8, 0, [0; 16], 0));
                let mut frame = m.popped.clone();
                frame.context = context as u8;
                expected.push(frame);
            }
        }
        let (mut left, mut cursor, mut context) = (137u16, 2030u16, 3u8);
        let mut actual = Vec::new();
        while left > 0 {
            let before = fast.ticks;
            let mut a = [0; 16];
            put(&mut a, 0, left as u64, 2);
            put(&mut a, 2, 17, 2);
            put(&mut a, 4, cursor as u64, 2);
            a[6] = context;
            fast.apply(&request(10, 0, a, 0));
            let done = (fast.ticks - before) as u16;
            assert!(done > 0);
            left -= done;
            cursor = fast.cursor;
            context = fast.next_context;
            while !fast.queue.is_empty() {
                fast.apply(&request(8, 0, [0; 16], 0));
                actual.push(fast.popped.clone());
            }
        }
        assert_eq!(actual, expected);
    }
}
