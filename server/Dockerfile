# Built from the root of the repository, because the web pages are part of this image.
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
COPY server/Cargo.toml server/Cargo.lock ./
RUN mkdir src && echo 'fn main() {}' > src/main.rs && touch src/lib.rs \
 && cargo build --release --locked && rm -r src

COPY server/build.rs ./
COPY server/migrations ./migrations
COPY server/src ./src
# Cargo goes by file times, and these files can be older than the placeholders above.
RUN touch src/main.rs src/lib.rs && cargo build --release --locked


FROM alpine:3.22@sha256:49340b346798875b5592e5d420241f2f9cfba5f47e62ebb1446a1b34734e898f
# The volumes take their owner and mode from these. The group is shared with Asterisk, and the
# extra bit on /generated gives new files that group.
RUN install -d -o 10001 -g 10000 -m 0700 /data \
 && install -d -o 10001 -g 10000 -m 2750 /generated
COPY --from=build /src/target/release/rusterisk-server /usr/local/bin/
COPY --from=web /src/dist /usr/share/rusterisk/web
USER 10001:10000
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s --start-period=30s --start-interval=1s \
  CMD ["rusterisk-server", "healthcheck"]
ENTRYPOINT ["rusterisk-server"]
