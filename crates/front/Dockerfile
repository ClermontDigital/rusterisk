# Built from the root of the repository, once for each of the two that run:
#
#   docker build --file crates/front/Dockerfile --target phones .
#   docker build --file crates/front/Dockerfile --target web .
#
# Both hold the same program. They differ in the user that it runs as, which is how the engine
# and the server know who stands at their socket.
#
# The image is named by digest too, so that a tag that moves cannot change what is built. To update
# it, change the tag and the digest together.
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
# It is in the same workspace, so Cargo wants to know about it. Nothing of it is built here.
COPY server/Cargo.toml server/
RUN for crate in crates/* server; do mkdir "$crate/src" && touch "$crate/src/lib.rs"; done \
 && echo 'fn main() {}' > crates/front/src/main.rs \
 && cargo build --release --locked --package front

COPY crates ./crates
# Cargo goes by file times, and these files can be older than the placeholders above.
RUN find crates -name '*.rs' -exec touch {} + \
 && cargo build --release --locked --package front
# A new volume takes over the owner of the folder that it is mounted at.
RUN install -d -o 10004 -g 10004 -m 0755 /empty/phones \
 && install -d -o 10003 -g 10003 -m 0755 /empty/web


# The program has everything it needs in it. So there is nothing else here: no shell, no other
# program and no library. The one folder is for the one file that a front writes. Its certificates
# and the socket behind it are mounted, and belong to others.
#
# Docker asks the front whether it is well: once a second while it starts, and every half minute
# after that. The program asks itself, because there is no other program here. The answer is yes
# when the front has run for ten seconds and finishes a TLS handshake.
FROM scratch AS phones
COPY --from=build /src/target/release/rusterisk-front /
COPY --from=build --chown=10004:10004 /empty/phones /problem
ENV RUSTERISK_FRONT=phones
USER 10004:10004
HEALTHCHECK --interval=30s --timeout=5s --start-period=60s --start-interval=1s \
  CMD ["/rusterisk-front", "healthcheck"]
ENTRYPOINT ["/rusterisk-front"]


FROM scratch AS web
COPY --from=build /src/target/release/rusterisk-front /
COPY --from=build --chown=10003:10003 /empty/web /problem
ENV RUSTERISK_FRONT=web
USER 10003:10003
HEALTHCHECK --interval=30s --timeout=5s --start-period=60s --start-interval=1s \
  CMD ["/rusterisk-front", "healthcheck"]
ENTRYPOINT ["/rusterisk-front"]
