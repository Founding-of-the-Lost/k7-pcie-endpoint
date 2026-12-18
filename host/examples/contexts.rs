#[cfg(windows)]
fn main() -> std::io::Result<()> {
    use mcpu_node_fabric::{
        model::{get, put},
        Client, ContextRun,
    };
    use std::{fs::File, io::Write};
    let a: Vec<String> = std::env::args().collect();
    let mut log = File::create(&a[2])?;
    let mut c = Client::connect(&a[1])?;
    assert_eq!(c.transact(1, 0, [0; 16])?.status(), 0);
    let mut v = [0; 16];
    put(&mut v, 0, 55, 2);
    put(&mut v, 2, 611, 2);
    assert_eq!(c.transact(15, 0, v)?.status(), 0);
    for (id, op, source, flags, imm) in [
        (0u8, 1u8, 0u8, 15u8, 0u32),
        (1, 12, 49, 7, 0),
        (2, 15, 48, 15, 31),
    ] {
        let mut v = [0; 16];
        v[..5].copy_from_slice(&[id, op, source, 48, flags]);
        put(&mut v, 5, u32::MAX as u64, 4);
        put(&mut v, 9, imm as u64, 4);
        assert_eq!(c.transact(2, 0, v)?.status(), 0);
    }
    assert_eq!(c.transact(4, 0, [0; 16])?.status(), 0);
    let mut seen = 0u32;
    let q = c.execute_contexts(
        ContextRun {
            count: 137,
            step: 17,
            offset: 2047,
            context: 3,
            full_evaluate: false,
            four_clock_control: false,
        },
        |f| {
            let id = ((seen + 3) & 3) as u8;
            let epoch = seen / 4 + 1;
            let row = (2047 + seen * 17) & 2047;
            assert_eq!(f.frame_context(), id);
            assert_eq!(f.frame_epoch(), epoch);
            assert_eq!(f.frame_generation(), 1);
            assert_eq!(
                f.entries().collect::<Vec<_>>(),
                vec![
                    (0, (55 + row * 611) & 65535),
                    (1, epoch * (epoch + 1) / 2),
                    (2, epoch % 32)
                ]
            );
            let hex: String = f
                .bytes
                .iter()
                .flat_map(|b| {
                    [
                        b"0123456789abcdef"[(b >> 4) as usize] as char,
                        b"0123456789abcdef"[(b & 15) as usize] as char,
                    ]
                })
                .collect();
            writeln!(log, "{{\"index\":{seen},\"reply\":\"{hex}\"}}")?;
            log.flush()?;
            seen += 1;
            Ok(())
        },
    )?;
    assert_eq!(seen, 137);
    assert_eq!(q.completed_ticks(), 137);
    assert_eq!(q.queue_len(), 0);
    assert_eq!(q.next_offset(), 280);
    assert_eq!(q.next_context(), 0);
    assert_eq!(q.remaining_ticks(), 0);
    assert_eq!(get(&q.bytes, 123, 8), 173);
    assert_eq!(get(&q.bytes, 131, 4), 8);
    writeln!(
        log,
        "CONTEXT_CLIENT_PASS frames=137 stops=8 cursor=280 next_context=0 cycles=173"
    )?;
    println!("CONTEXT_CLIENT_PASS frames=137 stops=8 cursor=280 next_context=0 cycles=173");
    Ok(())
}
#[cfg(not(windows))]
fn main() {
    eprintln!("Physical serial example requires Windows.");
}
