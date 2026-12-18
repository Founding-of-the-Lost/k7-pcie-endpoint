// Measures the CPU cost a DMA baseline would still pay per sync:
// the card DMAs a fresh copy into RAM, then the CPU finds what changed (diff vs. its mirror) and updates the mirror.
use std::hint::black_box;
use std::time::Instant;

fn diff_update(fresh: &[u64], mirror: &mut [u64]) -> usize {
    let mut changed = 0usize;
    for (m, f) in mirror.iter_mut().zip(fresh.iter()) {
        if *m != *f {
            *m = *f;
            changed += 1;
        }
    }
    changed
}

fn main() {
    let sizes: [usize; 5] = [256 << 10, 4 << 20, 64 << 20, 256 << 20, 1 << 30];
    println!("{{\"tool\":\"memdiff\",\"note\":\"CPU diff+update of a DMA'd snapshot vs mirror, 16 changed lines\"}}");
    for &bytes in &sizes {
        let n = bytes / 8;
        let mut fresh = vec![0u64; n];
        let mut mirror = vec![0u64; n];
        for i in 0..n {
            fresh[i] = (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        }
        mirror.copy_from_slice(&fresh);
        let reps = if bytes <= 4 << 20 { 200 } else if bytes <= 64 << 20 { 20 } else { 5 };
        let mut best = f64::MAX;
        let mut total = 0.0;
        for r in 0..reps + 1 {
            for j in 0..16 {
                let idx = ((j * 7919 + r * 104729) * 8) % n;
                fresh[idx] ^= 1;
            }
            let t = Instant::now();
            let c = diff_update(black_box(&fresh), black_box(&mut mirror));
            let us = t.elapsed().as_secs_f64() * 1e6;
            black_box(c);
            if r > 0 {
                best = best.min(us);
                total += us;
            }
        }
        let mean = total / reps as f64;
        println!(
            "{{\"bytes\":{},\"best_us\":{:.1},\"mean_us\":{:.1},\"gb_per_s\":{:.2}}}",
            bytes,
            best,
            mean,
            bytes as f64 / (best * 1e3)
        );
    }
}
