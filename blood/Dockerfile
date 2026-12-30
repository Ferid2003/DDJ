FROM debian:trixie-slim AS build
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates clang curl git lld && rm -rf /var/lib/apt/lists/*
ARG BLOOD=0.0.28
# The installer checks the toolchain against the release's SHA-256 sums.
RUN curl -fsSL "https://raw.githubusercontent.com/anomalyco/blood/v$BLOOD/tools/install/install.sh" -o /install.sh \
 && sh /install.sh --version "$BLOOD"
WORKDIR /src
COPY *.blood package.lock ./
# generic: also runs on CPUs older than a Raspberry Pi 5 or an Intel Haswell.
RUN BLOOD_CPU=generic /root/.blood/bin/blood build ddj.main.main -o /ddj

# The same base as the Rust image: glibc, CA certificates and a non-root user; no shell.
FROM gcr.io/distroless/cc-debian13:nonroot
COPY --from=build /ddj /usr/local/bin/ddj
ENTRYPOINT ["/usr/local/bin/ddj"]
