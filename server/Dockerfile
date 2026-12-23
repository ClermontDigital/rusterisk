# Images are named by digest too, so that a tag that moves cannot change what is built. To update
# one, change the tag and the digest together.
FROM rust:1.91-alpine3.22@sha256:8efbfb788786eeb127adc581394349c5fb567712156e0f8c2e499acadbc23756 AS build
# Set to limit the memory a build takes.
ARG CARGO_BUILD_JOBS
WORKDIR /src

# Build the dependencies on their own first, so that a change to our code does not repeat it.
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && echo 'fn main() {}' > src/main.rs && touch src/lib.rs \
 && cargo build --release --locked && rm -r src

COPY build.rs ./
COPY migrations ./migrations
COPY src ./src
# Cargo goes by file times, and these files can be older than the placeholders above.
RUN touch src/main.rs src/lib.rs && cargo build --release --locked


FROM alpine:3.22@sha256:49340b346798875b5592e5d420241f2f9cfba5f47e62ebb1446a1b34734e898f
# The volumes take their owner and mode from these. The group is shared with Asterisk, and the
# extra bit on /generated gives new files that group.
RUN install -d -o 10001 -g 10000 -m 0700 /data \
 && install -d -o 10001 -g 10000 -m 2750 /generated
COPY --from=build /src/target/release/rusterisk-server /usr/local/bin/
USER 10001:10000
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s --start-period=30s --start-interval=1s \
  CMD ["rusterisk-server", "healthcheck"]
ENTRYPOINT ["rusterisk-server"]
