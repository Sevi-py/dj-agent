//! Check that stems line up with their track and add back up to it:
//! `cargo run --release -p dj-core --example stemcheck -- track.mp3 <stems dir> [gain]`
use std::path::Path;

use dj_core::decode::{decode_file, resample};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let mix = resample(decode_file(Path::new(&args[1]))?, 48_000)?.mono();
    let gain: f32 = args.get(3).map_or(1.0, |g| g.parse().unwrap_or(1.0));
    let mut sum = vec![0.0f32; mix.len()];
    for name in ["vocals", "drums", "inst"] {
        let stem = resample(decode_file(&Path::new(&args[2]).join(format!("{name}.ogg")))?, 48_000)?.mono();
        println!("{name:<7} {} frames (track {})", stem.len(), mix.len());
        sum.iter_mut().zip(&stem).for_each(|(s, x)| *s += x / gain);
    }
    let seg = 60 * 48_000..(70 * 48_000).min(mix.len());
    let corr = |lag: i64| -> f64 {
        let (mut xy, mut xx, mut yy) = (0.0f64, 0.0, 0.0);
        for i in seg.clone() {
            let (x, y) = (mix[i] as f64, sum[(i as i64 + lag) as usize] as f64);
            xy += x * y;
            xx += x * x;
            yy += y * y;
        }
        xy / (xx * yy).sqrt()
    };
    let best = (-300..=300).max_by(|a, b| corr(*a).total_cmp(&corr(*b))).unwrap_or(0);
    let rms = |v: &[f32]| (v.iter().map(|x| (x * x) as f64).sum::<f64>() / v.len() as f64).sqrt();
    let level = 20.0 * (rms(&sum[seg.clone()]) / rms(&mix[seg.clone()])).log10();
    println!("lag {best} samples, correlation {:.4}, level {level:+.2} dB vs the track", corr(best));
    Ok(())
}
