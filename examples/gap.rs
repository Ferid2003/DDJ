// Gap check: drives the real player in a live voice channel and measures the silence between songs.
// It plays a 31 s Nokia ringtone twice with autoplay on random, so it sees one queue gap and one autoplay gap.
// The video must have a YouTube Mix for autoplay to find a related song; "Me at the zoo" has none.
// A gap is songbird's Playable event for the next track minus the End event of the previous one.
// Run (the deployed bot must not be in a voice channel of GUILD_ID):
//   set -a; . ./.env; set +a; cargo run --release --example gap
// Needs DISCORD_TOKEN, GUILD_ID, VOICE_CHANNEL_ID. MAX_GAP_SECS (default 1.5) is the bar for each gap.
// Exit 0 if both gaps were measured and are within the bar, 1 otherwise, 2 if the bot is already in voice.
// It registers no slash commands, so it can share the token with a running copy of the bot.

use std::{
    env,
    process::exit,
    time::{Duration, Instant},
};

use ddj::{
    player::{Autoplay, Cmd, Players},
    source,
};
use serenity::{
    async_trait,
    model::{
        guild::Guild,
        id::{ChannelId, GuildId},
    },
    prelude::*,
};
use songbird::{Event, EventContext, EventHandler as VoiceEventHandler, SerenityInit, TrackEvent};
use tokio::{
    sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
    time::{sleep, timeout_at},
};
use tracing_subscriber::EnvFilter;

const VIDEO: &str = "https://www.youtube.com/watch?v=6BNHn_Vl_q4";
const TIMEOUT: Duration = Duration::from_secs(120);

/// (event, when, track uuid)
type Rec = (&'static str, Instant, String);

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

struct Recorder(&'static str, UnboundedSender<Rec>);

#[async_trait]
impl VoiceEventHandler for Recorder {
    async fn act(&self, ctx: &EventContext<'_>) -> Option<Event> {
        if let EventContext::Track(tracks) = ctx {
            for (_, handle) in *tracks {
                let _ = self.1.send((self.0, Instant::now(), handle.uuid().to_string()));
            }
        }
        None
    }
}

/// Prints each event; returns the gaps before the second and third tracks.
async fn measure(events: &mut UnboundedReceiver<Rec>, start: Instant) -> Result<Vec<f64>, String> {
    let (mut last_end, mut playable, mut gaps) = (None, 0, Vec::new());
    while let Some((kind, at, id)) = events.recv().await {
        println!("{:7.2}s {kind:<8} {}", (at - start).as_secs_f64(), &id[..8]);
        match kind {
            "error" => return Err(format!("track {id} errored")),
            "end" => last_end = Some(at),
            _ => {
                playable += 1;
                if let Some(end) = last_end.take() {
                    gaps.push((at - end).as_secs_f64());
                }
                if playable == 3 {
                    return Ok(gaps);
                }
            },
        }
    }
    Err("event channel closed".into())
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

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn,ddj=info")))
        .init();
    let token = env::var("DISCORD_TOKEN").expect("DISCORD_TOKEN not set");
    let guild = GuildId::new(env_id("GUILD_ID"));
    let voice = ChannelId::new(env_id("VOICE_CHANNEL_ID"));
    let max_gap: f64 = env::var("MAX_GAP_SECS").map_or(1.5, |v| v.parse().expect("MAX_GAP_SECS is not a number"));
    let start = Instant::now();
    let deadline = (start + TIMEOUT).into();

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

    let Ok(Some(ctx)) = timeout_at(deadline, ready.recv()).await else { fail(1, "guild never became available") };
    let me = ctx.cache.current_user().id;
    let mine = ctx.cache.guild(guild).and_then(|g| g.voice_states.get(&me).and_then(|v| v.channel_id));
    if let Some(channel) = mine {
        fail(2, &format!("bot is already in voice channel {channel} (the deployed bot is probably playing); refusing"));
    }
    let Some(track) = source::resolve(VIDEO).await else { fail(1, "could not resolve the test video") };

    let players = Players::default();
    let player = players.get_or_spawn(&ctx, guild, voice, voice).await.unwrap_or_else(|e| fail(1, &e));
    // No human listens, so keep the empty-call timer from firing.
    player.send(Cmd::Occupancy(1)).await;
    let (tx, mut events) = unbounded_channel();
    let call = songbird::get(&ctx).await.expect("songbird registered").get(guild).expect("joined");
    {
        let mut call = call.lock().await;
        for (ev, name) in [(TrackEvent::Playable, "playable"), (TrackEvent::End, "end"), (TrackEvent::Error, "error")] {
            call.add_global_event(Event::Track(ev), Recorder(name, tx.clone()));
        }
    }
    player.send(Cmd::Autoplay(Autoplay::Random)).await;
    for _ in 0..2 {
        player.ask(|reply| Cmd::Enqueue(track.clone(), None, reply)).await;
    }

    let outcome = timeout_at(deadline, measure(&mut events, start))
        .await
        .unwrap_or_else(|_| Err(format!("timed out after {}s", TIMEOUT.as_secs())));

    player.send(Cmd::Stop).await;
    for _ in 0..100 {
        if players.get(guild).await.is_none() {
            break;
        }
        sleep(Duration::from_millis(100)).await;
    }
    shards.shutdown_all().await;

    let gaps = outcome.unwrap_or_else(|e| fail(1, &e));
    for (name, gap) in ["queue", "autoplay"].iter().zip(&gaps) {
        println!("gap {name}: {gap:.2}s");
    }
    if gaps.len() < 2 {
        fail(1, &format!("measured {} of 2 gaps", gaps.len()));
    }
    if gaps.iter().any(|&g| g > max_gap) {
        fail(1, &format!("a gap is over MAX_GAP_SECS={max_gap}"));
    }
    println!("PASS");
}
