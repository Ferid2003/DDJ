use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
    time::Duration,
};

use poise::ChoiceParameter;
use serenity::{
    all::{Cache, ChannelId, Context, GuildId, Http},
    async_trait,
};
use songbird::{
    Call, Event, EventContext, EventHandler as VoiceEventHandler, TrackEvent,
    tracks::{PlayMode, TrackHandle},
};
use tokio::{
    sync::{Mutex, mpsc, oneshot},
    task::JoinHandle,
    time::{Instant, sleep_until},
};

use crate::source::{self, Resolved, Track};

const EMPTY_AFTER_JOIN: Duration = Duration::from_secs(60);
const EMPTY_AFTER_LEAVE: Duration = Duration::from_secs(10);
/// Songs autoplay will not pick again.
const HISTORY: usize = 200;

#[derive(Clone, Copy, Debug, Default, PartialEq, ChoiceParameter)]
pub enum Repeat {
    #[default]
    #[name = "off"]
    Off,
    #[name = "one"]
    One,
    #[name = "all"]
    All,
}

/// What autoplay plays when the queue runs out; see `source::related`.
#[derive(Clone, Copy, Debug, Default, PartialEq, ChoiceParameter)]
pub enum Autoplay {
    #[default]
    #[name = "off"]
    Off,
    #[name = "artist"]
    Artist,
    #[name = "genre"]
    Genre,
    #[name = "random"]
    Random,
}

/// How the current track stopped.
#[derive(Clone, Copy, Debug)]
pub enum End {
    Finished,
    Skipped,
    /// Never replayed or re-queued, so a broken track cannot loop forever.
    Failed,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Next {
    Play(Track),
    /// The queue ran dry with autoplay on: look up a track for `mode` after the last of `played`, and none of them.
    /// Nothing `played` yet means any popular song.
    FetchRelated { mode: Autoplay, played: Vec<Track> },
    Idle,
}

#[derive(Debug, PartialEq)]
pub enum Enqueued {
    Playing,
    Queued(usize),
}

/// The queue as a pure state machine: no I/O, the actor carries out each `Next`.
#[derive(Clone, Default)]
pub struct Queue {
    current: Option<Track>,
    upcoming: VecDeque<Track>,
    /// Every track that ended, oldest first, up to `HISTORY`.
    played: VecDeque<Track>,
    pub repeat: Repeat,
    pub autoplay: Autoplay,
}

impl Queue {
    pub fn current(&self) -> Option<&Track> {
        self.current.as_ref()
    }

    pub fn enqueue(&mut self, track: Track) -> Enqueued {
        if self.current.is_none() {
            self.current = Some(track);
            Enqueued::Playing
        } else {
            self.upcoming.push_back(track);
            Enqueued::Queued(self.upcoming.len())
        }
    }

    pub fn advance(&mut self, end: End) -> Next {
        let Some(done) = self.current.take() else { return Next::Idle };
        if self.played.len() == HISTORY {
            self.played.pop_front();
        }
        self.played.push_back(done.clone());
        match (end, self.repeat) {
            (End::Failed, _) => {},
            (End::Finished, Repeat::One) => {
                self.current = Some(done.clone());
                return Next::Play(done);
            },
            (_, Repeat::All) => self.upcoming.push_back(done.clone()),
            (End::Finished | End::Skipped, Repeat::Off | Repeat::One) => {},
        }
        match self.upcoming.pop_front() {
            Some(next) => {
                self.current = Some(next.clone());
                Next::Play(next)
            },
            None => self.run_dry(),
        }
    }

    /// What comes next with no song left to play.
    fn run_dry(&self) -> Next {
        match self.autoplay {
            Autoplay::Off => Next::Idle,
            mode => Next::FetchRelated { mode, played: self.played.iter().cloned().collect() },
        }
    }

    /// What comes next if the current track finishes on its own.
    pub fn peek(&self) -> Next {
        self.clone().advance(End::Finished)
    }

    pub fn view(&self) -> String {
        let mut s = format!("**Queue** (repeat: {}, autoplay: {})\n", self.repeat.name(), self.autoplay.name());
        s += &self.current.as_ref().map_or("(idle)".into(), |t| format!("Playing: {}", t.title));
        for (i, t) in self.upcoming.iter().take(10).enumerate() {
            s += &format!("\n{}. {}", i + 1, t.title);
        }
        if self.upcoming.len() > 10 {
            s += &format!("\n...and {} more", self.upcoming.len() - 10);
        }
        s
    }
}

pub enum Cmd {
    /// The lookup, when the caller already ran it, is used only if the track plays now.
    Enqueue(Track, Option<Resolved>, oneshot::Sender<Enqueued>),
    Skip,
    Stop,
    Queue(oneshot::Sender<String>),
    NowPlaying(oneshot::Sender<Option<Track>>),
    Repeat(Repeat),
    Autoplay(Autoplay),
    /// From songbird; ignored unless `handle` is the track playing now.
    TrackEnded { handle: TrackHandle, failed: bool },
    /// Autoplay lookup result; ignored unless `epoch` is still current.
    Related { epoch: u64, track: Option<Track> },
    /// Humans in the bot's voice channel.
    Occupancy(usize),
}

#[derive(Clone)]
pub struct PlayerHandle(mpsc::Sender<Cmd>);

impl PlayerHandle {
    pub async fn send(&self, cmd: Cmd) {
        let _ = self.0.send(cmd).await;
    }

    /// `None` when the player stopped before answering.
    pub async fn ask<T>(&self, cmd: impl FnOnce(oneshot::Sender<T>) -> Cmd) -> Option<T> {
        let (tx, rx) = oneshot::channel();
        self.0.send(cmd(tx)).await.ok()?;
        rx.await.ok()
    }
}

/// One player per guild.
#[derive(Clone, Default)]
pub struct Players(Arc<Mutex<HashMap<GuildId, PlayerHandle>>>);

impl Players {
    pub async fn get(&self, guild: GuildId) -> Option<PlayerHandle> {
        self.0.lock().await.get(&guild).cloned()
    }

    /// Joins `voice` and starts a player, or returns the guild's running one.
    /// `Err` is a message for the user.
    pub async fn get_or_spawn(
        &self,
        ctx: &Context,
        guild: GuildId,
        voice: ChannelId,
        text: ChannelId,
    ) -> Result<PlayerHandle, String> {
        let songbird = songbird::get(ctx).await.expect("songbird registered");
        // ponytail: one lock across the join serialises /play for every guild; per-guild locks if that ever matters.
        let mut players = self.0.lock().await;
        if let Some(p) = players.get(&guild) {
            let here = match songbird.get(guild) {
                Some(call) => call.lock().await.current_channel(),
                None => None,
            };
            return match here {
                Some(c) if c == voice.into() => Ok(p.clone()),
                Some(c) => Err(format!("I'm already playing in <#{}>.", c.0)),
                None => Err("I'm leaving the call, try again in a moment.".into()),
            };
        }
        let call = match songbird.join(guild, voice).await {
            Ok(call) => call,
            Err(e) => {
                let _ = songbird.remove(guild).await;
                return Err(format!("Could not join <#{voice}>: {e}"));
            },
        };

        let (tx, rx) = mpsc::channel(32);
        let handle = PlayerHandle(tx.clone());
        let actor = Actor {
            queue: Queue::default(),
            call,
            playing: None,
            ahead: None,
            epoch: 0,
            text,
            http: ctx.http.clone(),
            tx,
        };
        let humans = humans_in(&ctx.cache, guild, voice);
        let (registry, me) = (self.clone(), handle.clone());
        tokio::spawn(async move {
            actor.run(rx, humans).await;
            // Leave before deregistering, so a new /play cannot join a call this is still tearing down.
            if let Err(e) = songbird.remove(guild).await {
                tracing::debug!("leave {guild}: {e}");
            }
            registry.0.lock().await.retain(|_, p| !p.0.same_channel(&me.0));
            tracing::info!("player for {guild} stopped");
        });
        players.insert(guild, handle.clone());
        Ok(handle)
    }
}

/// Non-bot users in `channel`; a member missing from the cache counts as human.
pub fn humans_in(cache: &Cache, guild: GuildId, channel: ChannelId) -> usize {
    let Some(g) = cache.guild(guild) else { return 0 };
    g.voice_states
        .values()
        .filter(|v| v.channel_id == Some(channel))
        .filter(|v| !v.member.as_ref().or(g.members.get(&v.user_id)).is_some_and(|m| m.user.bot))
        .count()
}

/// The lookup for what comes next, started while the current track plays.
struct Ahead {
    next: Next,
    task: JoinHandle<Option<(Track, Resolved)>>,
}

impl Drop for Ahead {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct Actor {
    queue: Queue,
    call: Arc<Mutex<Call>>,
    playing: Option<TrackHandle>,
    ahead: Option<Ahead>,
    /// Bumped on every playback change, so a stale autoplay lookup is dropped.
    epoch: u64,
    text: ChannelId,
    http: Arc<Http>,
    tx: mpsc::Sender<Cmd>,
}

impl Actor {
    async fn run(mut self, mut rx: mpsc::Receiver<Cmd>, humans: usize) {
        let mut leave_at = (humans == 0).then(|| Instant::now() + EMPTY_AFTER_JOIN);
        loop {
            self.look_ahead();
            let empty_timer = async {
                match leave_at {
                    Some(at) => sleep_until(at).await,
                    None => std::future::pending().await,
                }
            };
            let cmd = tokio::select! {
                cmd = rx.recv() => cmd,
                () = empty_timer => {
                    self.say("Everyone left the call, leaving.").await;
                    break;
                },
            };
            match cmd {
                None | Some(Cmd::Stop) => break,
                Some(Cmd::Enqueue(track, resolved, reply)) => {
                    let enqueued = self.queue.enqueue(track.clone());
                    if enqueued == Enqueued::Playing {
                        self.play(&track, resolved).await;
                    }
                    let _ = reply.send(enqueued);
                },
                Some(Cmd::Skip) =>
                    if self.queue.current().is_some() {
                        let next = self.queue.advance(End::Skipped);
                        self.go(next).await;
                    },
                Some(Cmd::Queue(reply)) => drop(reply.send(self.queue.view())),
                Some(Cmd::NowPlaying(reply)) => drop(reply.send(self.queue.current().cloned())),
                Some(Cmd::Repeat(r)) => self.queue.repeat = r,
                Some(Cmd::Autoplay(mode)) => {
                    self.queue.autoplay = mode;
                    // With nothing playing, no song's end will ask for the next one.
                    if self.queue.current().is_none() {
                        match self.queue.run_dry() {
                            Next::Idle => self.stop(), // drops a lookup still running
                            next => self.go(next).await,
                        }
                    }
                },
                Some(Cmd::TrackEnded { handle, failed }) => {
                    if self.playing.as_ref().is_none_or(|p| p.uuid() != handle.uuid()) {
                        continue;
                    }
                    self.playing = None;
                    if failed && let Some(t) = self.queue.current() {
                        let msg = format!("Could not play **{}**, skipping.", t.title);
                        self.say(&msg).await;
                    }
                    let next = self.queue.advance(if failed { End::Failed } else { End::Finished });
                    self.go(next).await;
                },
                Some(Cmd::Related { epoch, track }) if epoch == self.epoch => match track {
                    Some(t) => self.autoplay(t, None).await,
                    None => self.say("Queue finished, found nothing related to autoplay.").await,
                },
                Some(Cmd::Related { .. }) => {},
                Some(Cmd::Occupancy(0)) => {
                    leave_at.get_or_insert_with(|| Instant::now() + EMPTY_AFTER_LEAVE);
                },
                Some(Cmd::Occupancy(_)) => leave_at = None,
            }
        }
        self.stop();
    }

    /// Starts looking up what comes next, unless that lookup already runs.
    fn look_ahead(&mut self) {
        let next = self.queue.peek();
        if self.ahead.as_ref().is_some_and(|a| a.next == next) {
            return;
        }
        let task = match next.clone() {
            Next::Play(t) => Some(tokio::spawn(async move {
                let r = source::lookup(&t).await?;
                Some((t, r))
            })),
            Next::FetchRelated { mode, played } => Some(tokio::spawn(async move {
                let t = source::related(mode, &played).await?;
                let r = source::lookup(&t).await?;
                Some((t, r))
            })),
            Next::Idle => None,
        };
        self.ahead = task.map(|task| Ahead { next, task });
    }

    /// The lookup for `next` if it has finished. Never waits on yt-dlp: an unfinished one is left to `look_ahead`.
    async fn take_ahead(&mut self, next: &Next) -> Option<(Track, Resolved)> {
        let mut ahead = self.ahead.take_if(|a| a.next == *next && a.task.is_finished())?;
        (&mut ahead.task).await.ok().flatten()
    }

    async fn go(&mut self, next: Next) {
        let ready = self.take_ahead(&next).await;
        match (next, ready) {
            (Next::Play(t), ready) => {
                self.play(&t, ready.map(|(_, r)| r)).await;
                self.say(&format!("Now playing: **{}**", t.title)).await;
            },
            (Next::FetchRelated { .. }, Some((t, r))) => self.autoplay(t, Some(r)).await,
            (Next::FetchRelated { mode, played }, None) => {
                self.stop();
                let (epoch, tx) = (self.epoch, self.tx.clone());
                tokio::spawn(async move {
                    let track = source::related(mode, &played).await;
                    let _ = tx.send(Cmd::Related { epoch, track }).await;
                });
            },
            (Next::Idle, _) => {
                self.stop();
                self.say("Queue finished.").await;
            },
        }
    }

    async fn autoplay(&mut self, track: Track, resolved: Option<Resolved>) {
        self.queue.enqueue(track.clone());
        self.play(&track, resolved).await;
        self.say(&format!("Autoplay: **{}**", track.title)).await;
    }

    async fn play(&mut self, track: &Track, resolved: Option<Resolved>) {
        self.stop();
        let handle = self.call.lock().await.play_input(source::input(track, resolved));
        for ev in [TrackEvent::End, TrackEvent::Error] {
            let _ = handle.add_event(Event::Track(ev), Ended(self.tx.clone()));
        }
        self.playing = Some(handle);
    }

    fn stop(&mut self) {
        self.epoch += 1;
        if let Some(h) = self.playing.take() {
            let _ = h.stop();
        }
    }

    async fn say(&self, msg: &str) {
        if let Err(e) = self.text.say(&self.http, msg).await {
            tracing::warn!("announce in {}: {e}", self.text);
        }
    }
}

/// Forwards a track's end or error to its actor.
struct Ended(mpsc::Sender<Cmd>);

#[async_trait]
impl VoiceEventHandler for Ended {
    async fn act(&self, ctx: &EventContext<'_>) -> Option<Event> {
        if let EventContext::Track(tracks) = ctx {
            for (state, handle) in *tracks {
                let failed = matches!(state.playing, PlayMode::Errored(_));
                let _ = self.0.send(Cmd::TrackEnded { handle: (*handle).clone(), failed }).await;
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(id: &str) -> Track {
        let url = format!("https://youtu.be/{id}");
        Track { title: id.to_uppercase(), url, id: id.into(), artist: String::new(), secs: None }
    }

    fn queue(repeat: Repeat, autoplay: Autoplay, ids: &[&str]) -> Queue {
        let mut q = Queue { repeat, autoplay, ..Queue::default() };
        for id in ids {
            q.enqueue(t(id));
        }
        q
    }

    #[test]
    fn first_track_plays_and_later_ones_get_queue_positions() {
        let mut q = Queue::default();
        assert_eq!(q.enqueue(t("a")), Enqueued::Playing);
        assert_eq!(q.enqueue(t("b")), Enqueued::Queued(1));
        assert_eq!(q.enqueue(t("c")), Enqueued::Queued(2));
        assert_eq!(q.current(), Some(&t("a")));
    }

    #[test]
    fn repeat_off_plays_in_order_then_idles() {
        let mut q = queue(Repeat::Off, Autoplay::Off, &["a", "b", "c"]);
        assert_eq!(q.advance(End::Finished), Next::Play(t("b")));
        assert_eq!(q.advance(End::Skipped), Next::Play(t("c")));
        assert_eq!(q.advance(End::Finished), Next::Idle);
        assert_eq!(q.current(), None);
        assert_eq!(q.advance(End::Skipped), Next::Idle);
    }

    #[test]
    fn repeat_one_replays_until_skipped() {
        let mut q = queue(Repeat::One, Autoplay::Off, &["a", "b"]);
        assert_eq!(q.advance(End::Finished), Next::Play(t("a")));
        assert_eq!(q.advance(End::Finished), Next::Play(t("a")));
        assert_eq!(q.advance(End::Skipped), Next::Play(t("b")));
        assert_eq!(q.advance(End::Finished), Next::Play(t("b")));
    }

    #[test]
    fn repeat_all_cycles_the_queue_and_skip_keeps_the_track() {
        let mut q = queue(Repeat::All, Autoplay::Artist, &["a", "b"]);
        assert_eq!(q.advance(End::Finished), Next::Play(t("b")));
        assert_eq!(q.advance(End::Skipped), Next::Play(t("a")));
        assert_eq!(q.advance(End::Finished), Next::Play(t("b")));
    }

    #[test]
    fn failed_track_is_dropped_even_under_repeat() {
        let mut q = queue(Repeat::One, Autoplay::Off, &["a", "b"]);
        assert_eq!(q.advance(End::Failed), Next::Play(t("b")));
        let mut q = queue(Repeat::All, Autoplay::Off, &["a"]);
        assert_eq!(q.advance(End::Failed), Next::Idle);
    }

    #[test]
    fn autoplay_asks_for_a_track_in_its_mode_after_the_last_one_that_was_never_played() {
        let mut q = queue(Repeat::Off, Autoplay::Genre, &["a", "b"]);
        assert_eq!(q.advance(End::Finished), Next::Play(t("b")));
        let fetch = |played: &[&str]| Next::FetchRelated {
            mode: Autoplay::Genre,
            played: played.iter().map(|id| t(id)).collect(),
        };
        assert_eq!(q.advance(End::Finished), fetch(&["a", "b"]));
        assert_eq!(q.current(), None);
        // The related track arrives through the normal enqueue path.
        assert_eq!(q.enqueue(t("r")), Enqueued::Playing);
        assert_eq!(q.current(), Some(&t("r")));
        assert_eq!(q.advance(End::Skipped), fetch(&["a", "b", "r"]));
    }

    #[test]
    fn autoplay_mode_set_mid_song_decides_what_follows_it() {
        for mode in [Autoplay::Artist, Autoplay::Genre, Autoplay::Random] {
            let mut q = queue(Repeat::Off, Autoplay::Off, &["a"]);
            assert_eq!(q.peek(), Next::Idle);
            q.autoplay = mode;
            assert_eq!(q.peek(), Next::FetchRelated { mode, played: vec![t("a")] });
            q.autoplay = Autoplay::Off;
            assert_eq!(q.advance(End::Finished), Next::Idle);
        }
    }

    #[test]
    fn autoplay_history_keeps_the_latest_tracks() {
        let mut q = queue(Repeat::Off, Autoplay::Artist, &[]);
        let mut next = Next::Idle;
        for i in 0..=HISTORY {
            q.enqueue(t(&i.to_string()));
            next = q.advance(End::Finished);
        }
        let Next::FetchRelated { played, .. } = next else { panic!("{next:?}") };
        assert_eq!(played.len(), HISTORY);
        assert_eq!(played.first(), Some(&t("1")));
        assert_eq!(played.last(), Some(&t(&HISTORY.to_string())));
    }

    #[test]
    fn peek_shows_what_plays_after_the_current_track_finishes() {
        let mut q = queue(Repeat::Off, Autoplay::Off, &["a", "b"]);
        assert_eq!(q.peek(), Next::Play(t("b")));
        assert_eq!(q.current(), Some(&t("a")));
        assert_eq!(q.advance(End::Finished), Next::Play(t("b")));
        assert_eq!(queue(Repeat::One, Autoplay::Off, &["a", "b"]).peek(), Next::Play(t("a")));
        assert_eq!(queue(Repeat::All, Autoplay::Off, &["a"]).peek(), Next::Play(t("a")));
        assert_eq!(
            queue(Repeat::Off, Autoplay::Random, &["a"]).peek(),
            Next::FetchRelated { mode: Autoplay::Random, played: vec![t("a")] }
        );
        assert_eq!(queue(Repeat::Off, Autoplay::Off, &["a"]).peek(), Next::Idle);
        assert_eq!(Queue::default().peek(), Next::Idle);
    }

    #[test]
    fn view_lists_current_and_upcoming_with_modes() {
        let q = queue(Repeat::All, Autoplay::Artist, &["a", "b"]);
        assert_eq!(q.view(), "**Queue** (repeat: all, autoplay: artist)\nPlaying: A\n1. B");
        assert!(Queue::default().view().starts_with("**Queue** (repeat: off, autoplay: off)"));
        assert!(Queue::default().view().ends_with("(idle)"));
    }

    /// What an idle player plays within 40 s of `/autoplay mode`, after `last` played and was skipped.
    /// The call is never connected, so this needs no Discord.
    async fn autoplay_from_idle(last: Option<Track>, mode: Autoplay) -> Option<Track> {
        // Announcements go to a closed local port.
        let http = serenity::all::HttpBuilder::new("").proxy("http://127.0.0.1:9").ratelimiter_disabled(true).build();
        let (tx, rx) = mpsc::channel(32);
        let actor = Actor {
            queue: Queue::default(),
            call: Arc::new(Mutex::new(Call::standalone(GuildId::new(1), serenity::all::UserId::new(1)))),
            playing: None,
            ahead: None,
            epoch: 0,
            text: ChannelId::new(1),
            http: Arc::new(http),
            tx: tx.clone(),
        };
        tokio::spawn(actor.run(rx, 1));
        let player = PlayerHandle(tx);
        if let Some(t) = last {
            player.ask(|reply| Cmd::Enqueue(t, None, reply)).await;
            player.send(Cmd::Skip).await;
        }
        assert_eq!(player.ask(Cmd::NowPlaying).await, Some(None), "not idle");
        player.send(Cmd::Autoplay(mode)).await;
        let mut playing = None;
        for _ in 0..80 {
            playing = player.ask(Cmd::NowPlaying).await.flatten();
            if playing.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        player.send(Cmd::Stop).await;
        playing
    }

    #[tokio::test]
    #[ignore = "runs real yt-dlp against YouTube and Deezer"]
    async fn autoplay_starts_a_song_when_nothing_is_playing() {
        let queen = Track { artist: "Queen".into(), title: "Queen - Bohemian Rhapsody".into(), ..t("fJ9rUzIMcZQ") };
        let mut rows = vec![];
        for last in [None, Some(queen)] {
            for mode in [Autoplay::Artist, Autoplay::Genre, Autoplay::Random] {
                rows.push((last.clone(), mode, tokio::spawn(autoplay_from_idle(last.clone(), mode))));
            }
        }
        let (mut silent, mut foreign) = (vec![], vec![]);
        for (last, mode, row) in rows {
            let got = row.await.unwrap();
            let after = last.as_ref().map_or("nothing", |t| &t.title);
            println!("{mode:?} after {after}: {:?}", got.as_ref().map(|t| &t.title));
            match (got, &last) {
                (None, _) => silent.push((mode, after.to_owned())),
                (Some(got), Some(last)) => {
                    assert_ne!(got.id, last.id);
                    if mode == Autoplay::Artist {
                        assert_eq!(source::main_artist(&got.artist), "queen");
                    }
                },
                (Some(got), None) =>
                    if !source::english(&got.artist, &got.title).await {
                        foreign.push(got.title);
                    },
            }
        }
        assert!(silent.is_empty(), "nothing played: {silent:?}");
        assert!(foreign.is_empty(), "not in English: {foreign:?}");
    }
}
