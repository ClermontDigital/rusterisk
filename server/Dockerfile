# Built from the root of the repository, because the server is made of several crates and has the
# web pages in it:
#
#   docker build --file server/Dockerfile .
#
# Images are named by digest too, so that a tag that moves cannot change what is built. To update
# one, change the tag and the digest together.
FROM node:24-alpine3.22@sha256:191c9f0080fcbbc6547a85dc0ff7988072214a355aabdc1d2ec55a7dae5eea8a AS web
WORKDIR /src
# Exactly the packages in the lock file, and none of them may run anything while it is installed.
COPY web/package.json web/package-lock.json ./
RUN npm ci --ignore-scripts --no-audit --no-fund
COPY web ./
RUN npm run build


FROM rust:1.91-alpine3.22@sha256:8efbfb788786eeb127adc581394349c5fb567712156e0f8c2e499acadbc23756 AS build
# Set to limit the memory a build takes.
ARG CARGO_BUILD_JOBS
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
COPY server/Cargo.toml server/
RUN for crate in crates/* server; do mkdir "$crate/src" && touch "$crate/src/lib.rs"; done \
 && echo 'fn main() {}' | tee crates/engine/src/main.rs > server/src/main.rs \
 && cargo build --release --locked --package rusterisk-server

COPY crates/link/src ./crates/link/src
COPY crates/preface/src ./crates/preface/src
COPY crates/types/src ./crates/types/src
COPY server/build.rs ./server/
COPY server/migrations ./server/migrations
COPY server/src ./server/src
# Cargo goes by file times, and these files can be older than the placeholders above.
RUN find crates server -name '*.rs' -exec touch {} + \
 && cargo build --release --locked --package rusterisk-server


FROM alpine:3.22@sha256:49340b346798875b5592e5d420241f2f9cfba5f47e62ebb1446a1b34734e898f
# A new volume takes over the owner and the mode of the folder that it is mounted at.
RUN install -d -o 10001 -g 10001 -m 0700 /data \
 && install -d -o 10001 -g 10001 -m 0755 /run/web
COPY --from=build /src/target/release/rusterisk-server /usr/local/bin/
COPY --from=web /src/dist /usr/share/rusterisk/web
USER 10001:10001
# As long as an update waits for it. It brings its database up to date before it answers.
HEALTHCHECK --interval=30s --timeout=5s --start-period=180s --start-interval=1s \
  CMD ["rusterisk-server", "healthcheck"]
ENTRYPOINT ["rusterisk-server"]
