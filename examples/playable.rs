// Playback check without Discord: for each query, the first-song lookup (`source::fetch`), then what songbird's
// driver does before a track is Playable (open the stream, probe it), then 5 s of decoded audio, then the
// look-ahead lookup (`source::lookup`) of the same track and the lookup a track without one runs when it starts.
// Run: cargo run --release --example playable -- QUERY_OR_URL...   Exit 0 if every query played.
use std::{env, process::ExitCode, time::Instant};

use ddj::source;
use songbird::input::{
    Input, LiveInput,
    codecs::{get_codec_registry, get_probe},
};

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt().with_env_filter("warn,ddj=info,stream_lib=error").init();
    let mut failed = 0;
    for q in env::args().skip(1) {
        let start = Instant::now();
        let secs = || start.elapsed().as_secs_f64();
        let Some((track, r)) = source::fetch(&q).await else {
            println!("{q}\n    FAILED: nothing found after {:.2}s", secs());
            failed += 1;
            continue;
        };
        let looked = secs();
        let input = source::input(&track, Some(r)).make_playable_async(get_codec_registry(), get_probe()).await;
        let playable = secs();
        let decoded = match input {
            Ok(Input::Live(LiveInput::Parsed(mut p), _)) => tokio::task::spawn_blocking(move || {
                let rate = f64::from(p.decoder.codec_params().sample_rate.unwrap_or(48_000));
                let mut frames = 0;
                while (frames as f64) < 5.0 * rate {
                    let packet = p.format.next_packet().map_err(|e| e.to_string())?;
                    if packet.track_id() == p.track_id {
                        frames += p.decoder.decode(&packet).map_err(|e| e.to_string())?.frames();
                    }
                }
                Ok::<f64, String>(frames as f64 / rate)
            })
            .await
            .unwrap(),
            Ok(_) => Err("not parsed".into()),
            Err(e) => Err(e.to_string()),
        };
        let ahead = source::lookup(&track).await.is_some()
            && source::input(&track, None).make_playable_async(get_codec_registry(), get_probe()).await.is_ok();
        println!("{q}\n    {} ({})", track.title, track.url);
        println!("    lookup {looked:.2}s, playable {playable:.2}s (open {:.2}s)", playable - looked);
        match decoded {
            Ok(audio) if ahead => println!("    decoded {audio:.1}s of audio; look-ahead and start-time lookups ok"),
            Ok(_) => {
                println!("    FAILED: look-ahead or start-time lookup");
                failed += 1;
            },
            Err(e) => {
                println!("    FAILED: {e}");
                failed += 1;
            },
        }
    }
    if failed == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
