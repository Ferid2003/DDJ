# DDJ

A small Discord music bot. It plays YouTube (or anything yt-dlp can read) into a voice channel.

| Command | What it does |
| --- | --- |
| `/play <query>` | Search or URL. Joins your voice channel and plays, or queues. |
| `/skip` | Next song. |
| `/queue` | Current song, the next ten, repeat and autoplay state. |
| `/np` | The song playing now. |
| `/repeat <off\|one\|all>` | Repeat nothing, the current song, or the whole queue. |
| `/autoplay <on>` | When the queue runs out, play a related song from the YouTube Mix. |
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

`DISCORD_TOKEN` is the only setting. `RUST_LOG` overrides the default log filter `info,davey=warn`.
Slash commands register globally at startup; Discord can take a few minutes to show them the first time.

## Run with Docker

```sh
docker build -t ddj .
docker run -d --name ddj --restart unless-stopped --env-file .env --memory 256m --cpus 0.5 ddj
```

On a Raspberry Pi (64-bit OS only), build with `docker build --build-arg JOBS=2 -t ddj .`. A build on all
cores can run out of RAM or overload the power supply and reset the Pi.

YouTube changes often break old yt-dlp releases. Update it in the running container with
`docker exec ddj yt-dlp -U`, or rebuild the image to get the latest release.

## Run locally

Needs `yt-dlp` and `deno` on `PATH`, plus `cmake` or a system libopus to build.

```sh
cargo run --release
```

## Tests

```sh
cargo test                  # queue state machine
cargo test -- --ignored     # real yt-dlp search and related lookup
```

`examples/dave_spike.rs` is the voice regression check: it joins a channel, plays `spike/tone.ogg`, and
exits 0 only if Discord's DAVE encryption handshake held for the whole track. See the file header to run it.
