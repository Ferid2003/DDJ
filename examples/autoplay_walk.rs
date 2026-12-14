//! Walks the autoplay chain from a few seed searches with real yt-dlp and counts repeated videos.
//! Seeds run at once; each chain is sequential because every pick depends on the last.
//! Exits 0 only if no seed's chain repeats a video within `STEPS` songs.
//!
//!   cargo run --example autoplay_walk [STEPS]

use std::{collections::HashSet, fmt::Write};

use ddj::{player::Autoplay, source};

const SEEDS: [&str; 4] =
    ["never gonna give you up", "daft punk one more time", "billie eilish bad guy", "queen bohemian rhapsody"];

async fn walk(seed: &str, steps: usize) -> (String, usize) {
    let mut t = source::resolve(seed).await.expect("seed search");
    let mut played = vec![t.clone()];
    let (mut out, mut repeats) = (format!("\n# {seed}\n  0 {} {}\n", t.id, t.title), 0);
    for i in 1..=steps {
        let Some(next) = source::related(Autoplay::Random, &played).await else {
            let _ = writeln!(out, "  {i} (nothing related)");
            break;
        };
        t = next;
        let again = played.iter().any(|p| p.id == t.id);
        repeats += usize::from(again);
        let _ = writeln!(out, "  {i} {} {}{}", t.id, t.title, if again { "  <-- REPEAT" } else { "" });
        played.push(t.clone());
    }
    let unique: HashSet<_> = played.iter().map(|p| &p.id).collect();
    let _ = writeln!(out, "  {} plays, {} unique", played.len(), unique.len());
    (out, repeats)
}

#[tokio::main]
async fn main() {
    let steps: usize = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(12);
    let walks = SEEDS.map(|seed| tokio::spawn(walk(seed, steps)));
    let mut repeats = 0;
    for w in walks {
        let (out, r) = w.await.expect("walk");
        print!("{out}");
        repeats += r;
    }
    println!("\nrepeats: {repeats}");
    std::process::exit(i32::from(repeats > 0));
}
