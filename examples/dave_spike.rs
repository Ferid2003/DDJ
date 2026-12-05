// DAVE gate: join one voice channel, play one file, exit 0 only if it ends with the driver still connected.
// Regenerate the tone:
//   ffmpeg -f lavfi -i "sine=frequency=440:beep_factor=2:duration=15:sample_rate=48000" -ac 2 -c:a libopus -b:a 96k spike/tone.ogg
// Run:
//   DISCORD_TOKEN=... GUILD_ID=... VOICE_CHANNEL_ID=... cargo run --release --example dave_spike
// songbird exposes no DAVE state; the DAVE handshake is only visible through `davey` debug logs (default filter below).

use std::{
    env,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use serenity::{
    async_trait,
    model::{
        gateway::Ready,
        id::{ChannelId, GuildId},
    },
    prelude::*,
};
use songbird::{
    CoreEvent, Event, EventContext, EventHandler as VoiceEventHandler, SerenityInit, Songbird, TrackEvent,
    input::File,
    tracks::PlayMode,
};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tracing::{error, info};
use tracing_subscriber::EnvFilter;

type Outcome = Result<(), String>;

const DEFAULT_LOG: &str = "warn,dave_spike=info,songbird=info,davey=debug";

#[derive(Clone)]
struct Spike {
    done: UnboundedSender<Outcome>,
    connected: Arc<AtomicBool>,
}

#[async_trait]
impl VoiceEventHandler for Spike {
    async fn act(&self, ctx: &EventContext<'_>) -> Option<Event> {
        match ctx {
            EventContext::DriverConnect(d) => {
                self.connected.store(true, Ordering::SeqCst);
                info!("[spike] DriverConnect server={} ssrc={} channel={}", d.server, d.ssrc, d.channel_id);
            },
            EventContext::DriverReconnect(d) => {
                self.connected.store(true, Ordering::SeqCst);
                info!("[spike] DriverReconnect server={} ssrc={} channel={}", d.server, d.ssrc, d.channel_id);
            },
            EventContext::DriverDisconnect(d) => {
                self.connected.store(false, Ordering::SeqCst);
                // A DAVE rejection shows up as reason=Some(WsClosed(Some(DaveProtocolRequired))) (close code 4017).
                let msg = format!("DriverDisconnect kind={:?} reason={:?}", d.kind, d.reason);
                error!("[spike] {msg}");
                let _ = self.done.send(Err(msg));
            },
            EventContext::Track(tracks) =>
                for (state, _) in *tracks {
                    match &state.playing {
                        PlayMode::Play => info!("[spike] track Play volume={}", state.volume),
                        PlayMode::Errored(e) => {
                            error!("[spike] track Error: {e}");
                            let _ = self.done.send(Err(format!("track error: {e}")));
                        },
                        PlayMode::End | PlayMode::Stop if self.connected.load(Ordering::SeqCst) => {
                            info!("[spike] track End after {:?}, driver still connected", state.play_time);
                            let _ = self.done.send(Ok(()));
                        },
                        other => {
                            let _ = self.done.send(Err(format!("track {other:?} while driver not connected")));
                        },
                    }
                },
            _ => {},
        }
        None
    }
}

struct Handler {
    guild: GuildId,
    channel: ChannelId,
    audio: String,
    spike: Spike,
}

#[async_trait]
impl EventHandler for Handler {
    async fn ready(&self, ctx: Context, ready: Ready) {
        info!("[spike] gateway Ready as {}", ready.user.name);
        let manager = songbird::get(&ctx).await.expect("songbird registered");

        // Register before joining so the first DriverConnect is not missed.
        let call = manager.get_or_insert(self.guild);
        {
            let mut call = call.lock().await;
            for ev in [CoreEvent::DriverConnect, CoreEvent::DriverReconnect, CoreEvent::DriverDisconnect] {
                call.add_global_event(Event::Core(ev), self.spike.clone());
            }
        }

        if let Err(e) = manager.join(self.guild, self.channel).await {
            let _ = self.spike.done.send(Err(format!("join failed: {e:?}")));
            return;
        }
        info!("[spike] joined voice channel {}", self.channel);

        let track = call.lock().await.play_input(File::new(self.audio.clone()).into());
        for ev in [TrackEvent::Play, TrackEvent::End, TrackEvent::Error] {
            if let Err(e) = track.add_event(Event::Track(ev), self.spike.clone()) {
                let _ = self.spike.done.send(Err(format!("track event registration failed: {e}")));
            }
        }
    }
}

fn env_id(key: &str) -> u64 {
    env::var(key)
        .unwrap_or_else(|_| panic!("{key} not set"))
        .parse()
        .unwrap_or_else(|_| panic!("{key} is not a numeric id"))
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(DEFAULT_LOG)))
        .init();

    let token = env::var("DISCORD_TOKEN").expect("DISCORD_TOKEN not set");
    let guild = GuildId::new(env_id("GUILD_ID"));
    let channel = ChannelId::new(env_id("VOICE_CHANNEL_ID"));
    let audio = env::var("SPIKE_AUDIO").unwrap_or_else(|_| "spike/tone.ogg".into());
    assert!(std::path::Path::new(&audio).is_file(), "SPIKE_AUDIO {audio} is not a file");

    let (done, mut outcome) = unbounded_channel::<Outcome>();
    let spike = Spike { done: done.clone(), connected: Arc::default() };
    let manager = Songbird::serenity();

    let mut client = Client::builder(&token, GatewayIntents::GUILDS | GatewayIntents::GUILD_VOICE_STATES)
        .event_handler(Handler { guild, channel, audio, spike })
        .register_songbird_with(manager.clone())
        .await
        .expect("client build failed");
    let shards = client.shard_manager.clone();
    tokio::spawn(async move {
        if let Err(e) = client.start().await {
            let _ = done.send(Err(format!("gateway: {e}")));
        }
    });

    let result = match tokio::time::timeout(Duration::from_secs(60), outcome.recv()).await {
        Ok(Some(r)) => r,
        Ok(None) => Err("outcome channel closed".into()),
        Err(_) => Err("timed out after 60s".into()),
    };

    let _ = manager.remove(guild).await;
    shards.shutdown_all().await;

    match result {
        Ok(()) => info!("[spike] PASS"),
        Err(e) => {
            error!("[spike] FAIL: {e}");
            std::process::exit(1);
        },
    }
}
