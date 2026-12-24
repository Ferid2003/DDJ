use crate::{
    player::{Autoplay, Cmd, Enqueued, PlayerHandle, Players, Repeat},
    source,
};
use poise::ChoiceParameter;
use serenity::all::{ChannelId, Context, GuildId};

#[derive(Default)]
pub struct Data {
    pub players: Players,
}

pub type Error = Box<dyn std::error::Error + Send + Sync>;
type Ctx<'a> = poise::Context<'a, Data, Error>;

pub fn all() -> Vec<poise::Command<Data, Error>> {
    vec![play(), skip(), queue(), np(), repeat(), autoplay(), stop()]
}

/// Play a song by search terms or URL, or add it to the queue
#[poise::command(slash_command, guild_only)]
async fn play(ctx: Ctx<'_>, #[description = "Search terms or a URL"] query: String) -> Result<(), Error> {
    let guild = ctx.guild_id().ok_or("guild only")?;
    let Some(voice) = caller_voice(ctx).await? else { return Ok(()) };
    let work = play_query(&ctx.data().players, ctx.serenity_context(), guild, voice, ctx.channel_id(), &query);
    let (deferred, reply) = tokio::join!(ctx.defer(), work);
    deferred?;
    ctx.say(reply).await?;
    Ok(())
}

/// What `/play` does once it knows the caller's voice channel. Returns the reply.
pub async fn play_query(
    players: &Players,
    ctx: &Context,
    guild: GuildId,
    voice: ChannelId,
    text: ChannelId,
    query: &str,
) -> String {
    let nothing = || format!("Nothing found for: {query}");
    let (track, resolved, player) = if players.get(guild).await.is_none() {
        // The first song: look it up in full while joining voice, so it starts as soon as both are done.
        let (found, player) = tokio::join!(source::fetch(query), players.get_or_spawn(ctx, guild, voice, text));
        let Some((track, resolved)) = found else {
            // Leave the call this joined for nothing, unless another /play started a song meanwhile.
            if let Ok(p) = player
                && p.ask(Cmd::NowPlaying).await.flatten().is_none()
            {
                p.send(Cmd::Stop).await;
            }
            return nothing();
        };
        (track, Some(resolved), player)
    } else {
        // Queued behind a playing song: the cheaper search answers sooner, and look-ahead looks it up later.
        let Some(track) = source::resolve(query).await else { return nothing() };
        (track, None, players.get_or_spawn(ctx, guild, voice, text).await)
    };
    let player = match player {
        Ok(p) => p,
        Err(msg) => return msg,
    };
    match player.ask(|tx| Cmd::Enqueue(track.clone(), resolved, tx)).await {
        Some(Enqueued::Playing) => format!("Now playing: **{}**", track.title),
        Some(Enqueued::Queued(n)) => format!("Queued #{n}: **{}**", track.title),
        None => "The player just stopped, try again.".into(),
    }
}

/// Skip the current song
#[poise::command(slash_command, guild_only)]
async fn skip(ctx: Ctx<'_>) -> Result<(), Error> {
    if let Some(p) = player(ctx).await? {
        p.send(Cmd::Skip).await;
        ctx.say("Skipped.").await?;
    }
    Ok(())
}

/// Show the queue
#[poise::command(slash_command, guild_only)]
async fn queue(ctx: Ctx<'_>) -> Result<(), Error> {
    if let Some(p) = player(ctx).await? {
        ctx.say(p.ask(Cmd::Queue).await.unwrap_or_else(|| "Nothing playing.".into())).await?;
    }
    Ok(())
}

/// Show the song playing now
#[poise::command(slash_command, guild_only)]
async fn np(ctx: Ctx<'_>) -> Result<(), Error> {
    if let Some(p) = player(ctx).await? {
        let reply = match p.ask(Cmd::NowPlaying).await.flatten() {
            Some(t) => format!("Now playing: **{}**\n<{}>", t.title, t.url),
            None => "Nothing playing.".into(),
        };
        ctx.say(reply).await?;
    }
    Ok(())
}

/// Repeat nothing, the current song, or the whole queue
#[poise::command(slash_command, guild_only)]
async fn repeat(ctx: Ctx<'_>, mode: Repeat) -> Result<(), Error> {
    if let Some(p) = player(ctx).await? {
        p.send(Cmd::Repeat(mode)).await;
        ctx.say(format!("Repeat: {}", mode.name())).await?;
    }
    Ok(())
}

/// When the queue runs out, play songs by the same artist, of the same genre, or at random
#[poise::command(slash_command, guild_only)]
async fn autoplay(ctx: Ctx<'_>, mode: Autoplay) -> Result<(), Error> {
    let guild = ctx.guild_id().ok_or("guild only")?;
    let players = &ctx.data().players;
    if mode != Autoplay::Off && players.get(guild).await.is_none() {
        let Some(voice) = caller_voice(ctx).await? else { return Ok(()) };
        ctx.defer().await?;
        if let Err(msg) = players.get_or_spawn(ctx.serenity_context(), guild, voice, ctx.channel_id()).await {
            ctx.say(msg).await?;
            return Ok(());
        }
    }
    if let Some(p) = player(ctx).await? {
        p.send(Cmd::Autoplay(mode)).await;
        ctx.say(format!("Autoplay: {}", mode.name())).await?;
    }
    Ok(())
}

/// Stop, clear the queue and leave the voice channel
#[poise::command(slash_command, guild_only)]
async fn stop(ctx: Ctx<'_>) -> Result<(), Error> {
    if let Some(p) = player(ctx).await? {
        p.send(Cmd::Stop).await;
        ctx.say("Stopped.").await?;
    }
    Ok(())
}

/// The caller's voice channel, after replying "Join a voice channel first." when they are in none.
async fn caller_voice(ctx: Ctx<'_>) -> Result<Option<ChannelId>, Error> {
    let author = ctx.author().id;
    let voice = ctx.guild().and_then(|g| g.voice_states.get(&author).and_then(|v| v.channel_id));
    if voice.is_none() {
        ctx.say("Join a voice channel first.").await?;
    }
    Ok(voice)
}

/// The guild's player, after replying "Nothing playing." when there is none.
async fn player(ctx: Ctx<'_>) -> Result<Option<PlayerHandle>, Error> {
    let p = ctx.data().players.get(ctx.guild_id().ok_or("guild only")?).await;
    if p.is_none() {
        ctx.say("Nothing playing.").await?;
    }
    Ok(p)
}
