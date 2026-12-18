//! RAM diagnostic through Client only: no Model and no host per-word RAM scan.
#[cfg(windows)]
fn main() -> std::io::Result<()> {
    use mcpu_node_fabric::{
        model::{get, put, request},
        Client, Reply,
    };
    use std::{fs::File, io::Write};
    fn hex(bytes: &[u8]) -> String {
        let digits = b"0123456789abcdef";
        let mut out = String::with_capacity(bytes.len() * 2);
        for &byte in bytes {
            out.push(digits[usize::from(byte >> 4)] as char);
            out.push(digits[usize::from(byte & 15)] as char);
        }
        out
    }
    fn cmd(
        c: &mut Client,
        log: &mut File,
        op: u8,
        flags: u8,
        args: [u8; 16],
    ) -> std::io::Result<Reply> {
        let q = c.transact(op, flags, args)?;
        assert_eq!(q.status(), 0, "command {op}");
        // Client validates the echoed sequence; reconstruct its deterministic request for the audit log.
        let p = request(op, flags, args, q.bytes[4]);
        writeln!(
            log,
            "{{\"request\":\"{}\",\"response\":\"{}\"}}",
            hex(&p),
            hex(&q.bytes)
        )?;
        log.flush()?;
        Ok(q)
    }
    fn run_args(n: u16, offset: u16) -> [u8; 16] {
        let mut a = [0; 16];
        put(&mut a, 0, n.into(), 2);
        put(&mut a, 2, 1, 2);
        put(&mut a, 9, offset.into(), 2);
        a
    }
    let args: Vec<_> = std::env::args().collect();
    let mut log = File::create(args.get(2).expect("raw output path"))?;
    let mut c = Client::connect(args.get(1).expect("COM port"))?;
    cmd(&mut c, &mut log, 1, 0, [0; 16])?;
    let (mut checks, mut detected, mut recovered, mut frames) = (0u64, 0u64, 0u64, 0u64);
    let mut last_cycles = 0;
    for (seed, stride, invert) in [(0u16, 1u16, 0u16), (65535, 65535, 65535)] {
        let mut a = [0; 16];
        put(&mut a, 0, seed.into(), 2);
        put(&mut a, 2, stride.into(), 2);
        cmd(&mut c, &mut log, 15, 0, a)?;
        for damaged in [false, true] {
            let mut seen = [false; 32];
            let mut restored = [false; 32];
            let mut pending = [None; 32];
            if damaged {
                for bank in 0..32usize {
                    let row = ((313 + 59 * bank) & 2047) as u16;
                    let word = (seed.wrapping_add(row.wrapping_mul(stride)))
                        ^ ((bank as u16).wrapping_mul(1237));
                    let mut a = [0; 16];
                    a[0] = bank as u8;
                    put(&mut a, 1, row.into(), 2);
                    put(&mut a, 3, (word ^ (1u16 << (bank % 16))).into(), 2);
                    cmd(&mut c, &mut log, 5, 0, a)?;
                    let mut verify = [0; 16];
                    verify[0] = bank as u8;
                    put(&mut verify, 1, row.into(), 2);
                    let q = cmd(&mut c, &mut log, 6, 0, verify)?;
                    assert_eq!(
                        get(&q.bytes, 119, 4),
                        u64::from(word ^ (1u16 << (bank % 16)))
                    );
                }
            }
            for base in (0..32usize).step_by(7) {
                let count = (32 - base).min(7);
                let mut nodes = [(1u8, 48u8, 48u8, 0u8, 0u32); 16];
                nodes[0] = (11, 49, 48, 5, 2047);
                for j in 0..count {
                    let bank = base + j;
                    let source = 1 + 2 * j;
                    nodes[source] = (
                        4,
                        32,
                        48,
                        5,
                        (invert ^ ((bank as u16).wrapping_mul(1237))).into(),
                    );
                    nodes[source + 1] = (8, bank as u8, (32 + source) as u8, 7, 0);
                }
                for (i, (op, x, y, flags, k)) in nodes.into_iter().enumerate() {
                    let mut a = [0; 16];
                    a[..5].copy_from_slice(&[i as u8, op, x, y, flags]);
                    put(&mut a, 5, u32::MAX.into(), 4);
                    put(&mut a, 9, k.into(), 4);
                    cmd(&mut c, &mut log, 2, 0, a)?;
                }
                let q = cmd(&mut c, &mut log, 4, 0, [0; 16])?;
                let generation = get(&q.bytes, 12, 4);
                let q = cmd(&mut c, &mut log, 7, 2, run_args(2, 0))?;
                let start = get(&q.bytes, 8, 4) as u32;
                let offset = (start.wrapping_sub(1) & 2047) as u16;
                let mut q = cmd(&mut c, &mut log, 7, 0, run_args(2048, offset))?;
                assert_eq!(get(&q.bytes, 8, 4), u64::from(start) + 2048);
                assert_eq!(q.remaining_ticks(), 0);
                assert!(q.queue_len() <= 15);
                checks += 2048 * count as u64;
                while q.queue_len() != 0 {
                    q = cmd(&mut c, &mut log, 8, 0, [0; 16])?;
                    assert_eq!(q.frame_context(), 4);
                    assert_eq!(u64::from(q.frame_generation()), generation);
                    let e = q.frame_epoch();
                    let relative = e.wrapping_sub(start).wrapping_sub(1);
                    assert!(relative < 2048);
                    let row = (u32::from(offset) + relative) & 2047;
                    frames += 1;
                    for (node, value) in q.entries() {
                        assert!(node >= 2 && node % 2 == 0);
                        let j = usize::from((node - 2) / 2);
                        assert!(j < count);
                        let bank = base + j;
                        assert!(value <= 1);
                        if value == 0 {
                            assert!(damaged);
                            assert_eq!(row, ((313 + 59 * bank) & 2047) as u32);
                            assert!(!seen[bank]);
                            seen[bank] = true;
                            pending[bank] = Some(e);
                            detected += 1;
                        } else if let Some(error_epoch) = pending[bank].take() {
                            assert_eq!(e, error_epoch + 1);
                            assert!(!restored[bank]);
                            restored[bank] = true;
                            recovered += 1;
                        }
                    }
                }
                for j in 0..count {
                    let mut a = [0; 16];
                    a[0] = (2 + 2 * j) as u8;
                    let q = cmd(&mut c, &mut log, 9, 0, a)?;
                    assert_eq!(get(&q.bytes, 119, 4), 1);
                    last_cycles = get(&q.bytes, 123, 8);
                }
            }
            if damaged {
                assert!(seen.iter().all(|x| *x));
                assert!(restored.iter().all(|x| *x));
            }
            assert!(pending.iter().all(Option::is_none));
        }
    }
    assert_eq!((checks, detected, recovered), (262144, 64, 64));
    println!("MEMORY_CLIENT_PASS word_checks={checks} injected=64 detected={detected} recovered={recovered} frames={frames} cycles={last_cycles}");
    Ok(())
}
#[cfg(not(windows))]
fn main() {
    eprintln!("Physical serial diagnostic requires Windows.");
}
