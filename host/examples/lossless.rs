#[cfg(windows)]
fn main() -> std::io::Result<()> {
    use mcpu_node_fabric::{
        model::{get, put},
        Client,
    };
    use std::{fs::File, io::Write};
    let args: Vec<_> = std::env::args().collect();
    let mut log = File::create(args.get(2).expect("output log"))?;
    let mut client = Client::connect(args.get(1).expect("COM5"))?;
    let q = client.transact(1, 0, [0; 16])?;
    assert_eq!(q.status(), 0);
    for epoch in 0..100u16 {
        let row = epoch * 17;
        let value = row.wrapping_mul(37) ^ 0xa55a;
        let mut a = [0; 16];
        put(&mut a, 1, row as u64, 2);
        put(&mut a, 3, value as u64, 2);
        assert_eq!(client.transact(5, 0, a)?.status(), 0);
    }
    for (id, op, src, flags, imm) in [(0u8, 1u8, 0u8, 3u8, 0u32), (1, 15, 48, 7, 31)] {
        let mut a = [0; 16];
        a[..5].copy_from_slice(&[id, op, src, 48, flags]);
        put(&mut a, 5, u32::MAX as u64, 4);
        put(&mut a, 9, imm as u64, 4);
        assert_eq!(client.transact(2, 0, a)?.status(), 0);
    }
    assert_eq!(client.transact(4, 0, [0; 16])?.status(), 0);
    let mut seen = 0u32;
    let q = client.execute_lossless(100, 0, 17, 0, 0, |frame| {
        seen += 1;
        let hex: String = frame
            .bytes
            .iter()
            .flat_map(|b| {
                [
                    b"0123456789abcdef"[(b >> 4) as usize] as char,
                    b"0123456789abcdef"[(b & 15) as usize] as char,
                ]
            })
            .collect();
        writeln!(log, "{{\"epoch\":{seen},\"reply\":\"{hex}\"}}")?;
        log.flush()?;
        assert_eq!(frame.frame_context(), 4);
        assert_eq!(frame.frame_epoch(), seen);
        assert_eq!(frame.frame_generation(), 1);
        let row = ((seen - 1) * 17) as u16;
        let value = row.wrapping_mul(37) ^ 0xa55a;
        assert_eq!(
            frame.entries().collect::<Vec<_>>(),
            vec![(0, value as u32), (1, seen % 32)]
        );

        Ok(())
    })?;
    assert_eq!(seen, 100);
    assert_eq!(q.completed_ticks(), 100);
    assert_eq!(q.queue_len(), 0);
    assert_eq!(q.remaining_ticks(), 0);
    assert_eq!(q.next_offset(), 1700);
    // Four execution clocks per tick, plus two initial source clocks; prefetched rows survive queue stops.
    assert_eq!(get(&q.bytes, 123, 8), 4 * 100 + 2);
    assert_eq!(get(&q.bytes, 131, 4), 6);
    writeln!(
        log,
        "CLIENT_LOSSLESS_PASS frames=100 ticks=100 queue_stops=6 cursor=1700"
    )?;
    println!("CLIENT_LOSSLESS_PASS frames=100 ticks=100 queue_stops=6 cursor=1700");
    Ok(())
}
#[cfg(not(windows))]
fn main() {
    eprintln!("This physical serial example requires Windows; the core model is portable.");
}
