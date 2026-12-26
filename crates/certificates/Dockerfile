# Built from the root of the repository:
#
#   docker build --file crates/certificates/Dockerfile .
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
 && echo 'fn main() {}' > crates/certificates/src/main.rs \
 && cargo build --release --locked --package certificates

COPY crates ./crates
# Cargo goes by file times, and these files can be older than the placeholders above.
RUN find crates -name '*.rs' -exec touch {} + \
 && cargo build --release --locked --package certificates


# The program has everything it needs in it, also the list of those who can vouch for an authority.
# So there is nothing else here: no shell, no other program and no library. Its three folders are
# mounted, and each of them has to belong to its user.
#
# Nobody asks it whether it is well. It sleeps nearly all the time, each of its waits has an end, and
# whether the orders work is for the server to say, which reads that from a file.
FROM scratch
COPY --from=build /src/target/release/rusterisk-certificates /
USER 10005:10005
ENTRYPOINT ["/rusterisk-certificates"]
