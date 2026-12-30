# DDJ

A small Discord music bot. It plays YouTube (or anything yt-dlp can read) into a voice channel.

| Command | What it does |
| --- | --- |
| `/play <query>` | Search or URL. Joins your voice channel and plays, or queues. |
| `/skip` | Next song. |
| `/queue` | Current song, the next ten, repeat and autoplay modes. |
| `/np` | The song playing now. |
| `/repeat <off\|one\|all>` | Repeat nothing, the current song, or the whole queue. |
| `/autoplay <off\|artist\|genre\|random>` | When the queue runs out, keep playing songs: by the last song's artist, of the genre most songs of this session have (as Deezer files their albums), or from the YouTube Mixes of random songs of this session, by an artist not heard in the last 10 songs. Genre and random play songs in English, going by their lyrics on LRCLIB, so instrumentals are left out too. Artist plays the artist's songs in any language. Never a song already played this session. With nothing playing, it starts right away: after the last song, or from a random song in English of Deezer's top 100 when none has played (the bot joins your voice channel if it is in none). |
| `/stop` | Clear the queue and leave. |

The bot leaves on its own 60 s after joining an empty call, or 10 s after the last person leaves.

## Setup

1. Create an application at <https://discord.com/developers/applications>, add a bot, copy its token.
2. Invite it with Connect, Speak, View Channels and Send Messages (`permissions=3148800`):

   ```
   https://discord.com/oauth2/authorize?client_id=<APPLICATION_ID>&permissions=3148800&scope=bot+applications.commands
   ```

3. Put the token in `.env`:

   ```
   DISCORD_TOKEN=...
   ```

`DISCORD_TOKEN` is the only setting. `RUST_LOG` overrides the default log filter `info,davey=warn,stream_lib=error`.
Slash commands register globally at startup; Discord can take a few minutes to show them the first time.

## Run with Docker

```sh
docker build -t ddj .
docker run -d --name ddj --restart unless-stopped --env-file .env --memory 256m --cpus 0.5 ddj
```

### Raspberry Pi

Don't build on the Pi: compiling the bot can exhaust its RAM or power supply and reset it. Every push to
`main` builds an arm64 image on GitHub. On the Pi (64-bit OS only), log in once with a token that has the
`read:packages` scope, then pull and run it:

```sh
docker login ghcr.io -u <github-user>
docker pull ghcr.io/ferid2003/ddj:latest
docker run -d --name ddj --restart unless-stopped --env-file .env --memory 256m --cpus 0.5 ghcr.io/ferid2003/ddj:latest
```

To update, `docker pull` again, then remove and rerun the container. If you must build on a Pi, cap the
parallel jobs with `docker build --build-arg JOBS=1 -t ddj .`.

YouTube changes often break old yt-dlp releases. The image can't update yt-dlp in place; rebuild it
(or pull a newer one) to get the latest release.

## Run locally

Needs `yt-dlp` and `deno` on `PATH`, plus `cmake` or a system libopus to build.

```sh
cargo run --release
```

## Blood version

[`blood/`](blood/) holds a second version of the bot, written only in [Blood](https://github.com/anomalyco/blood),
without yt-dlp, deno or libopus. It is an experiment, and the Rust bot above is the one to use.

**It is not a 1:1 copy.** It follows the Rust bot as of commit `f2d970b`, so it lacks what came later, such as
autoplay in English only, `/autoplay` starting a song by itself, and the fallback when YouTube refuses an audio file.
`/play` takes search words or a link, as in the Rust bot, but links to sites other than YouTube don't work. Its TLS and
encryption are unaudited. [`blood/README.md`](blood/README.md) lists the differences.

| | Rust (`f2d970b`) | Blood |
| --- | --- | --- |
| Docker image | 293 MB | 47 MB |
| Idle: memory | 10.4 MB | 7.4 MB |
| Idle: CPU, of one core | 0.04% | 1.2% |
| Playing: memory | 16 MB | 23.5 MB |
| Playing: CPU, of one core | 0.9% | 1.8% |
| Starting a song: peak memory | 393 MB | 21.5 MB |
| Starting a song: CPU time | 6.2 s | 0.4 s |

Memory counts the bot and the programs it starts. "Starting a song" is the lookup, joining the call and the first 8 s of
playing; its CPU time is work done, not how long you wait.

**These numbers are a rough indication, not proof. There are not enough tests to back them up:**

- Each bot was measured once, with one song given as a link, so searching was not measured: about 20 s idle and 45 s
  playing, on an x86-64 PC and not a Raspberry Pi.
- Small test programs drove each bot's player. They are not in this repository, so the numbers can't be reproduced from it.
- The Rust side is an older commit. Its song start and Docker image have changed since, so those rows may no longer hold.
- The Rust bot ran the PC's own yt-dlp and deno, not the ones in the image. Both count towards its memory and CPU time.

## Tests

```sh
cargo test                  # queue state machine, autoplay artist, repeat and language filters
cargo test -- --ignored     # real yt-dlp search, language lookups and one autoplay pick per mode
cargo run --release --example autoplay_walk [artist|genre|random|all] [STEPS] [SONG]
```

`examples/autoplay_walk.rs` walks 10 autoplay picks (or `STEPS`) after each of six sessions in each mode with real
yt-dlp, YouTube, Deezer and LRCLIB, no Discord needed. Two of the sessions have Turkish songs. It exits 0 only if no
chain repeats a video or song, every artist pick is by the last song's artist, every genre pick has the session's most
common Deezer genre, 8 of 10 genre and random picks are in English, and 8 of 10 random picks are by different artists.
`SONG` keeps only the sessions with that song, such as `tarkan`. `.claude/skills/verify-autoplay/` explains how to
run and read it.

`examples/dave_spike.rs` is the voice regression check: it joins a channel, plays `spike/tone.ogg`, and
exits 0 only if Discord's DAVE encryption handshake held for the whole track. See the file header to run it.

`examples/gap.rs` checks that the next song is looked up while the current one plays. It drives the real
player in `VOICE_CHANNEL_ID` of `GUILD_ID` and exits 0 only if the silence before a queued song and before
an autoplay song are each at most `MAX_GAP_SECS` (default 1.5). It refuses to run while the bot is in voice
there. Run it with `set -a; . ./.env; set +a; cargo run --release --example gap`.
