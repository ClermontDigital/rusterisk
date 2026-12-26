# Built from the root of the repository, because the engine is made of several crates:
#
#   docker build --file crates/engine/Dockerfile .
#
# The image is named by digest too, so that a tag that moves cannot change what is built. To update
# it, change the tag and the digest together.
FROM rust:1.91-alpine3.22@sha256:8efbfb788786eeb127adc581394349c5fb567712156e0f8c2e499acadbc23756 AS build
# Set to limit the memory a build takes.
ARG CARGO_BUILD_JOBS
# Set for a release. The build then fails as long as something is missing that a release has to have,
# or something is in it that only tests may have.
ARG RUSTERISK_RELEASE
# This takes longer to build, and makes a smaller program. What sets a call up is built to be small.
# What works on every packet of sound is built to be fast: the sound itself, what seals it for a
# browser, and the cipher and the hash of that. Those are the crates in `FAST`.
ENV CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 \
    CARGO_PROFILE_RELEASE_OPT_LEVEL=s
ENV FAST="--config profile.release.package.sound.opt-level=3 \
    --config profile.release.package.sealed.opt-level=3 \
    --config profile.release.package.aes.opt-level=3 \
    --config profile.release.package.sha1.opt-level=3"
WORKDIR /src

# Build the dependencies on their own first, so that a change to our code does not repeat it.
COPY Cargo.toml Cargo.lock ./
COPY crates/calls/Cargo.toml crates/calls/
COPY crates/certificates/Cargo.toml crates/certificates/
COPY crates/engine/Cargo.toml crates/engine/
COPY crates/front/Cargo.toml crates/front/
COPY crates/link/Cargo.toml crates/link/
COPY crates/messages/Cargo.toml crates/messages/
COPY crates/names/Cargo.toml crates/names/
COPY crates/office/Cargo.toml crates/office/
COPY crates/preface/Cargo.toml crates/preface/
COPY crates/sealed/Cargo.toml crates/sealed/
COPY crates/sip/Cargo.toml crates/sip/
COPY crates/sound/Cargo.toml crates/sound/
COPY crates/steady/Cargo.toml crates/steady/
COPY crates/types/Cargo.toml crates/types/
COPY crates/webs/Cargo.toml crates/webs/
# It is in the same workspace, so Cargo wants to know about it. Nothing of it is built here.
COPY server/Cargo.toml server/
RUN for crate in crates/* server; do mkdir "$crate/src" && touch "$crate/src/lib.rs"; done \
 && echo 'fn main() {}' > crates/engine/src/main.rs \
 && cargo build --release --locked $FAST --package engine

COPY crates ./crates
# Cargo goes by file times, and these files can be older than the placeholders above.
RUN find crates -name '*.rs' -exec touch {} + \
 && cargo build --release --locked $FAST --package engine
# A new volume takes over the owner of the folder that it is mounted at.
RUN install -d -o 10002 -g 10002 -m 0755 /empty
# What callers leave is for the group of the server as well. What is made in there gets that group.
RUN install -d -m 0755 /folders && install -d -o 10002 -g 10001 -m 2750 /folders/voicemail


# The program has everything it needs in it, also the time zones. So there is nothing else here: no
# shell, no other program and no library.
FROM scratch
COPY --from=build /src/target/release/rusterisk-engine /
COPY --from=build --chown=10002:10002 /empty /run/engine
COPY --from=build --chown=10002:10002 /empty /var/lib/engine
COPY --from=build --chown=10002:10001 /folders/ /
USER 10002:10002
# In the first minute, for which an update waits, Docker asks once a second until it says yes.
HEALTHCHECK --interval=30s --timeout=5s --start-period=60s --start-interval=1s \
  CMD ["/rusterisk-engine", "healthcheck"]
ENTRYPOINT ["/rusterisk-engine"]
