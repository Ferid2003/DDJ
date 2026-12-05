mod commands;
mod player;
mod source;

use poise::serenity_prelude::{self as serenity, FullEvent, GatewayIntents};
use songbird::SerenityInit;
use tokio::signal::unix::{SignalKind, signal};
use tracing_subscriber::EnvFilter;

use crate::{
    commands::{Data, Error},
    player::{Cmd, humans_in},
};

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,davey=warn")))
        .init();
    let token = std::env::var("DISCORD_TOKEN").expect("DISCORD_TOKEN not set");

    let framework = poise::Framework::builder()
        .options(poise::FrameworkOptions {
            commands: commands::all(),
            event_handler: |fw, event| Box::pin(on_event(fw, event)),
            ..Default::default()
        })
        .setup(|ctx, ready, fw| {
            Box::pin(async move {
                poise::builtins::register_globally(ctx, &fw.options().commands).await?;
                tracing::info!("connected as {}, commands registered", ready.user.name);
                Ok(Data::default())
            })
        })
        .build();

    let mut client = serenity::Client::builder(&token, GatewayIntents::GUILDS | GatewayIntents::GUILD_VOICE_STATES)
        .framework(framework)
        .register_songbird()
        .await
        .expect("client build failed");

    // As PID 1 in a container, an unhandled SIGTERM is ignored and `docker stop` waits 10 s.
    let shards = client.shard_manager.clone();
    tokio::spawn(async move {
        let mut term = signal(SignalKind::terminate()).expect("SIGTERM handler");
        tokio::select! {
            _ = term.recv() => {},
            _ = tokio::signal::ctrl_c() => {},
        }
        shards.shutdown_all().await;
    });

    if let Err(e) = client.start().await {
        tracing::error!("gateway: {e}");
        std::process::exit(1);
    }
}

/// Keeps each player's view of its call current: who is in it, and whether the bot still is.
async fn on_event(fw: poise::FrameworkContext<'_, Data, Error>, event: &FullEvent) -> Result<(), Error> {
    let FullEvent::VoiceStateUpdate { new, .. } = event else { return Ok(()) };
    let Some(guild) = new.guild_id else { return Ok(()) };
    let Some(player) = fw.user_data.players.get(guild).await else { return Ok(()) };
    let cache = &fw.serenity_context.cache;
    let bot = cache.current_user().id;
    let bot_channel = cache.guild(guild).and_then(|g| g.voice_states.get(&bot).and_then(|v| v.channel_id));
    player
        .send(match bot_channel {
            Some(channel) => Cmd::Occupancy(humans_in(cache, guild, channel)),
            None => Cmd::Stop, // disconnected or kicked from voice
        })
        .await;
    Ok(())
}
