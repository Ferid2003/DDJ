FROM rust:1-slim-trixie AS build
# songbird's opus2 builds the libopus it vendors with cmake and links it statically,
# so the runtime image needs no libopus. LIBOPUS_NO_PKG keeps it from picking up a system copy.
RUN apt-get update && apt-get install -y --no-install-recommends cmake make curl unzip && rm -rf /var/lib/apt/lists/*
ENV LIBOPUS_NO_PKG=1
# yt-dlp_linux is x86_64 only; other machines (a Raspberry Pi is aarch64) get yt-dlp_linux_<arch>.
# The onedir build (a .zip) starts about twice as fast as the single-file one, which unpacks itself on every run.
RUN case "$(uname -m)" in x86_64) a=yt-dlp_linux ;; *) a="yt-dlp_linux_$(uname -m)" ;; esac \
 && curl -fsSL -o /yt-dlp.zip "https://github.com/yt-dlp/yt-dlp/releases/latest/download/$a.zip" \
 && unzip -q /yt-dlp.zip -d /yt-dlp && mv "/yt-dlp/$a" /yt-dlp/yt-dlp
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src src
# Parallel rustc jobs. On a Raspberry Pi use --build-arg JOBS=1 or 2: all cores at once can exhaust RAM or the power supply.
ARG JOBS=default
RUN cargo build --release --locked --bin ddj --jobs "$JOBS"

# glibc, libgcc, CA certificates and a non-root user; no shell.
FROM gcr.io/distroless/cc-debian13:nonroot
# yt-dlp needs a JavaScript runtime for YouTube; it finds deno on PATH.
COPY --from=denoland/deno:bin /deno /usr/local/bin/deno
# ponytail: the onedir build cannot update itself (`yt-dlp -U`); rebuild the image for a newer yt-dlp.
COPY --from=build /yt-dlp /opt/yt-dlp
ENV PATH=/opt/yt-dlp:$PATH
COPY --from=build /src/target/release/ddj /usr/local/bin/ddj
ENTRYPOINT ["/usr/local/bin/ddj"]
