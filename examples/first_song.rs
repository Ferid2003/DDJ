// First-song latency: what /play does for a first request, timed against live Discord and YouTube.
// For each query, with the bot not in voice: call `commands::play_query` (the body of /play after it defers),
// wait for songbird's Playable event for the track, then stop and leave before the next query.
// `total` is Playable minus the moment play_query was called. `joined` is songbird's DriverConnect.
// With YTDLP_TRACE naming a file that a yt-dlp wrapper appends "<start> <end> <exit> <args>" to, every
// yt-dlp run inside the window is listed too, and `open` is Playable minus the end of the last one:
// the stream request and probe. run-first.sh in .claude/skills/verify-ddj sets the wrapper up.
// Run (the deployed bot must not be in a voice channel of GUILD_ID):
//   set -a; . ./.env; set +a; cargo run --release --example first_song [QUERY...]
// Needs DISCORD_TOKEN, GUILD_ID, VOICE_CHANNEL_ID. MAX_FIRST_SECS (default 3) is the bar for the median and max total.
// Exit 0 if every query played within the bar, 1 otherwise, 2 if the bot is already in voice.

use std::{
    env, fs,
    process::exit,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use ddj::{commands::play_query, player::Cmd, player::Players};
use serenity::{
    async_trait,
    model::{
        guild::Guild,
        id::{ChannelId, GuildId},
    },
    prelude::*,
};
use songbird::{CoreEvent, Event, EventContext, EventHandler as VoiceEventHandler, SerenityInit, TrackEvent};
use tokio::{
    sync::mpsc::{UnboundedSender, unbounded_channel},
    time::{sleep, timeout},
};
use tracing_subscriber::EnvFilter;

/// Searches and URLs, none of them the gap harness's video.
const QUERIES: [&str; 8] = [
    "daft punk around the world",
    "https://www.youtube.com/watch?v=fJ9rUzIMcZQ",
    "billie eilish bad guy",
    "https://youtu.be/djV11Xbc914",
    "abba dancing queen",
    "https://www.youtube.com/watch?v=9bZkp7q19f0",
    "the weeknd blinding lights",
    "https://www.youtube.com/watch?v=hTWKbfoikeg",
];
const PER_QUERY: Duration = Duration::from_secs(60);

struct Handler {
    guild: GuildId,
    ready: UnboundedSender<Context>,
}

#[async_trait]
impl EventHandler for Handler {
    async fn guild_create(&self, ctx: Context, guild: Guild, _: Option<bool>) {
        if guild.id == self.guild {
            let _ = self.ready.send(ctx);
        }
    }
}

struct Recorder(&'static str, UnboundedSender<(&'static str, f64, String)>);

#[async_trait]
impl VoiceEventHandler for Recorder {
    async fn act(&self, ctx: &EventContext<'_>) -> Option<Event> {
        let detail = match ctx {
            EventContext::Track(tracks) => tracks.iter().map(|(state, _)| format!("{:?}", state.playing)).collect(),
            _ => String::new(),
        };
        let _ = self.1.send((self.0, now(), detail));
        None
    }
}

fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).expect("clock after 1970").as_secs_f64()
}

/// One query's timeline, in seconds after play_query was called.
#[derive(Default)]
struct Run {
    ytdlp: Vec<(f64, f64)>,
    joined: Option<f64>,
    replied: f64,
    total: f64,
}

impl Run {
    fn open(&self) -> Option<f64> {
        self.ytdlp.iter().map(|r| r.1).reduce(f64::max).map(|end| self.total - end)
    }
}

/// yt-dlp runs that started at or after `t0`, from the wrapper's trace.
fn ytdlp_runs(t0: f64, until: f64) -> Vec<(f64, f64)> {
    let Ok(path) = env::var("YTDLP_TRACE") else { return Vec::new() };
    let trace = fs::read_to_string(path).unwrap_or_default();
    let mut runs = Vec::new();
    for line in trace.lines() {
        let mut f = line.split(' ');
        let (Some(Ok(s)), Some(Ok(e))) = (f.next().map(str::parse::<f64>), f.next().map(str::parse::<f64>)) else {
            continue;
        };
        if s >= t0 && s <= until {
            println!("    yt-dlp {:5.2} -> {:5.2} ({:.2}s) exit {}", s - t0, e - t0, e - s, f.collect::<Vec<_>>().join(" "));
            runs.push((s - t0, e - t0));
        }
    }
    runs
}

fn env_id(key: &str) -> u64 {
    env::var(key)
        .unwrap_or_else(|_| panic!("{key} not set"))
        .parse()
        .unwrap_or_else(|_| panic!("{key} is not a numeric id"))
}

fn fail(code: i32, msg: &str) -> ! {
    eprintln!("FAIL: {msg}");
    exit(code)
}

/// Median and max, or `-` when no run had the stage.
fn stat(mut xs: Vec<f64>) -> String {
    if xs.is_empty() {
        return "    -          -".into();
    }
    xs.sort_by(f64::total_cmp);
    let median = if xs.len() % 2 == 1 { xs[xs.len() / 2] } else { (xs[xs.len() / 2 - 1] + xs[xs.len() / 2]) / 2.0 };
    format!("{median:5.2}s  {:5.2}s", xs[xs.len() - 1])
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn,ddj=info")))
        .init();
    let token = env::var("DISCORD_TOKEN").expect("DISCORD_TOKEN not set");
    let guild = GuildId::new(env_id("GUILD_ID"));
    let voice = ChannelId::new(env_id("VOICE_CHANNEL_ID"));
    let bar: f64 = env::var("MAX_FIRST_SECS").map_or(3.0, |v| v.parse().expect("MAX_FIRST_SECS is not a number"));
    let args: Vec<String> = env::args().skip(1).collect();
    let queries: Vec<&str> = if args.is_empty() { QUERIES.to_vec() } else { args.iter().map(String::as_str).collect() };

    let (ready_tx, mut ready) = unbounded_channel();
    let mut client = Client::builder(&token, GatewayIntents::GUILDS | GatewayIntents::GUILD_VOICE_STATES)
        .event_handler(Handler { guild, ready: ready_tx })
        .register_songbird()
        .await
        .expect("client build failed");
    let shards = client.shard_manager.clone();
    tokio::spawn(async move {
        if let Err(e) = client.start().await {
            fail(1, &format!("gateway: {e}"));
        }
    });
    let Ok(Some(ctx)) = timeout(PER_QUERY, ready.recv()).await else { fail(1, "guild never became available") };
    let me = ctx.cache.current_user().id;
    if let Some(channel) = ctx.cache.guild(guild).and_then(|g| g.voice_states.get(&me).and_then(|v| v.channel_id)) {
        fail(2, &format!("bot is already in voice channel {channel} (the deployed bot is probably playing); refusing"));
    }
    let songbird = songbird::get(&ctx).await.expect("songbird registered");
    let players = Players::default();

    let mut runs = Vec::new();
    let mut failures = 0;
    for query in &queries {
        let (tx, mut events) = unbounded_channel();
        {
            // Registered before play_query joins, so the join itself is seen.
            let call = songbird.get_or_insert(guild);
            let mut call = call.lock().await;
            for (ev, name) in [
                (Event::Core(CoreEvent::DriverConnect), "joined"),
                (Event::Track(TrackEvent::Playable), "playable"),
                (Event::Track(TrackEvent::Error), "error"),
            ] {
                call.add_global_event(ev, Recorder(name, tx.clone()));
            }
        }
        println!("\n{query}");
        let t0 = now();
        let reply = play_query(&players, &ctx, guild, voice, voice, query).await;
        let mut run = Run { replied: now() - t0, ..Run::default() };
        println!("    reply  {:5.2}  {reply}", run.replied);
        let outcome = timeout(PER_QUERY, async {
            while let Some((kind, at, detail)) = events.recv().await {
                match kind {
                    "joined" => run.joined = Some(at - t0),
                    "playable" => return Ok(at - t0),
                    _ => return Err(format!("track errored: {detail}")),
                }
            }
            Err("event channel closed".into())
        })
        .await
        .unwrap_or_else(|_| Err("no Playable within 60 s".into()));
        let end = now();
        run.ytdlp = ytdlp_runs(t0, end);
        if let Some(j) = run.joined {
            println!("    joined {j:5.2}");
        }
        match outcome {
            Ok(total) => {
                run.total = total;
                println!("    playable {total:5.2}  (open {:.2}s)", run.open().unwrap_or(f64::NAN));
                runs.push(run);
            },
            Err(e) => {
                failures += 1;
                println!("    FAILED: {e}");
            },
        }
        if let Some(p) = players.get(guild).await {
            p.send(Cmd::Stop).await;
        }
        for _ in 0..100 {
            if players.get(guild).await.is_none() {
                break;
            }
            sleep(Duration::from_millis(100)).await;
        }
        let _ = songbird.remove(guild).await;
        // Let Discord see the bot leave before the next join.
        sleep(Duration::from_secs(2)).await;
    }
    shards.shutdown_all().await;

    let col = |f: &dyn Fn(&Run) -> Option<f64>| stat(runs.iter().filter_map(f).collect());
    println!("\n{} runs, {failures} failed. stage           median    max", runs.len());
    println!("first yt-dlp run          {}", col(&|r| r.ytdlp.first().map(|y| y.1 - y.0)));
    println!("second yt-dlp run         {}", col(&|r| r.ytdlp.get(1).map(|y| y.1 - y.0)));
    println!("joined (from start)       {}", col(&|r| r.joined));
    println!("reply (from start)        {}", col(&|r| Some(r.replied)));
    println!("open (stream to Playable) {}", col(&|r| r.open()));
    println!("total (to Playable)       {}", col(&|r| Some(r.total)));
    let totals: Vec<f64> = runs.iter().map(|r| r.total).collect();
    if failures > 0 || runs.len() < queries.len() {
        fail(1, &format!("{failures} of {} queries did not play", queries.len()));
    }
    if totals.iter().any(|&t| t > bar) {
        fail(1, &format!("a first song took over MAX_FIRST_SECS={bar}"));
    }
    println!("PASS");
}
