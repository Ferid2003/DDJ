FROM rust:1-slim-trixie AS build
# songbird's opus2 builds the libopus it vendors with cmake and links it statically,
# so the runtime image needs no libopus. LIBOPUS_NO_PKG keeps it from picking up a system copy.
RUN apt-get update && apt-get install -y --no-install-recommends cmake make && rm -rf /var/lib/apt/lists/*
ENV LIBOPUS_NO_PKG=1
ADD https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_linux /yt-dlp
RUN chmod 755 /yt-dlp
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src src
RUN cargo build --release --locked --bin ddj

# glibc, libgcc, CA certificates and a non-root user; no shell.
FROM gcr.io/distroless/cc-debian13:nonroot
# yt-dlp needs a JavaScript runtime for YouTube; it finds deno on PATH.
COPY --from=denoland/deno:bin /deno /usr/local/bin/deno
# Owned by the bot user so `docker exec <container> yt-dlp -U` can update it in place.
COPY --from=build --chown=nonroot:nonroot /yt-dlp /usr/local/bin/yt-dlp
COPY --from=build /src/target/release/ddj /usr/local/bin/ddj
ENTRYPOINT ["/usr/local/bin/ddj"]
