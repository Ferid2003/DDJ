# DDJ in Blood

A version of the Rust bot in this repository, written only in [Blood](https://github.com/anomalyco/blood).
It has no yt-dlp, deno, ffmpeg, libopus or libdave: YouTube lookups, the WebM reader, Discord's gateway and voice
protocols, and DAVE end-to-end encryption (MLS) are all here. The binary is about 2.5 MB and links only libc.

It is an experiment and not a 1:1 copy. It has the same commands and replies as the Rust bot had at commit `f2d970b`.
The [main README](../README.md#blood-version) compares their size, CPU and memory, with the limits of those numbers.

## Differences from the Rust bot

- **Autoplay:** as of `f2d970b`. It follows the last song only, doesn't check that songs are in English, and `/autoplay`
  only sets the mode: it neither starts a song nor joins a channel.
- **Refused audio files:** there is no fallback to YouTube's HLS audio. After three retries the song is skipped.
- **Links:** YouTube videos and playlists only. yt-dlp's other sites are answered with "Nothing found for: ...".
- **Audio:** only videos with an Opus track play. Nothing is transcoded.
- **TLS:** Blood's own, which its authors call unaudited and not for production. The bot token travels over it. To use
  AWS-LC (C) instead, replace `tls.Unaudited` in `main.blood` with `tls.awslc.Sys, tls.awslc.Live`, add
  `Dep { name: "tls.awslc", source: .Blood, caps: [.Fs, .Random], allow_ffi: true }` to `package.blood`, and run
  `blood pkg lock`.
- **When YouTube changes:** there is no `yt-dlp -U`. The client this bot poses as is at the top of `youtube.blood`.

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

`blood test` covers the queue, the autoplay filters, the player, every command's reply, the WebM reader and the
audio encryption: DAVE's frame keys against a vector from the Rust library `davey`, and the voice packets against the
Rust `chacha20poly1305` crate that songbird uses.

No test here covers the MLS group handshake (`mls.blood`; only checked by hand against `davey`), a live call, YouTube, Raspberry Pi hardware, or CPU and memory use. Live playback, reconnecting and
the gap between songs were only checked by hand.
