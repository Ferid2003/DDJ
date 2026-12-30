# DDJ in Blood

A version of the Rust bot in this repository, written only in [Blood](https://github.com/anomalyco/blood).
It needs no yt-dlp, deno or libopus: YouTube and Deezer lookups, the WebM reader, Discord's gateway and voice protocols,
and DAVE end-to-end encryption (MLS) are all written here. The binary is about 2.4 MB on x86-64 and links only libc.

It is an experiment and not a 1:1 copy. It has the same commands and replies as the Rust bot had at commit `f2d970b`.
The [main README](../README.md#blood-version) compares their size, CPU and memory, with the limits of those numbers.

## Differences from the Rust bot

- **What `/play` takes:** search words, looked up on YouTube as in the Rust bot, or a link to a YouTube video or playlist
  (its first video). Links to other sites, which yt-dlp can read, are answered with "Nothing found for: ...".
- **Audio:** only videos with an Opus track play, and that track is sent as it is. The Rust bot can decode other formats.
- **Refused audio files:** there is no fallback to YouTube's HLS audio. After three retries in a row the song is skipped.
- **First song:** it is looked up before joining the call. The Rust bot now does both at once.
- **Autoplay:** as of `f2d970b`. Artist and genre follow the last song, and genre and random pick from the YouTube Mixes
  of the last three songs; the Rust bot now draws genre and random from the whole session. Songs are not checked to be in
  English, and there is no fallback to Deezer's top 100. `/autoplay` only sets the mode: it neither starts a song nor
  joins a channel.
- **TLS and encryption:** Blood's own, which its authors call unaudited and not for production. The bot token travels
  over that TLS. The MLS code in `mls.blood` was written for this bot and is unaudited too. To use
  AWS-LC (C) instead, replace `tls.Unaudited` in `main.blood` with `tls.awslc.Sys, tls.awslc.Live`, add
  `Dep { name: "tls.awslc", source: .Blood, caps: [.Fs, .Random], allow_ffi: true }` to `package.blood`, and run
  `blood pkg lock`. That changes only TLS: the voice encryption still uses Blood's own code.
- **When YouTube changes:** a newer yt-dlp usually fixes the Rust bot. Here the code has to change; start with the two
  clients this bot poses as, at the top of `youtube.blood`.

## Run

Needs Blood 0.0.28 and Clang 16 or newer. `DISCORD_TOKEN` is the only setting; `RUST_LOG` overrides the log level (`info`).

```sh
cd blood
blood build ddj.main.main -o ./ddj
set -a; . ../.env; set +a
./ddj
```

Or with Docker, from this directory:

```sh
docker build -t ddj-blood .
docker run -d --name ddj-blood --restart unless-stopped --env-file ../.env --memory 128m --cpus 0.5 ddj-blood
```

Don't run it beside the Rust bot with the same token: both would answer every command.

## Tests

`blood test` covers the queue, the artist, random and repeat filters of autoplay, the player, at least one reply of every
command, reading links and sample YouTube answers, the WebM reader, and parts of the audio encryption: DAVE's frame keys
against a vector from the Rust library `davey`, and the voice packets against the Rust `chacha20poly1305` crate that
songbird uses.

It does not cover the MLS group handshake (`mls.blood`), live calls, live YouTube or Deezer, or CPU and memory use. The
handshake was only checked by hand against `davey`. Joining, playing, the queue, skip, autoplay, stop, reconnecting and
the gap between songs were only checked by hand in a live call. On a Raspberry Pi, YouTube refused some videos to an
older build; whether a later fix cured that is not confirmed.
