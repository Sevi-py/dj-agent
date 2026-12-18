//! Analyze audio files and print tempo/key: `cargo run --release -p dj-core --example analyze -- <files>`
use std::time::Instant;

fn main() -> anyhow::Result<()> {
    for path in std::env::args().skip(1) {
        let t = Instant::now();
        let audio = dj_core::decode::decode_file(std::path::Path::new(&path))?;
        let dec = t.elapsed();
        let a = dj_core::analysis::analyze(&audio.mono(), audio.sample_rate);
        println!(
            "{:>7.2} bpm  offset {:.3}s  key {:<10} {:<4} energy {:.2}  (decode {:?}, analyze {:?})  {}",
            a.bpm,
            a.beat_offset,
            a.key.unwrap_or_default(),
            a.camelot.unwrap_or_default(),
            a.energy,
            dec,
            t.elapsed() - dec,
            path
        );
        if std::env::var("GRID").is_ok() {
            let (res, agree) =
                dj_core::analysis::grid_residuals_ms(&audio.mono(), audio.sample_rate, a.bpm, a.beat_offset);
            let line: Vec<String> = res.iter().map(|(_, ms)| format!("{ms:.0}")).collect();
            println!("    grid agreement {:.0}%  residuals(ms): {}", agree * 100.0, line.join(" "));
        }
    }
    Ok(())
}
