# Softphones and test scripts for the end-to-end call tests. Their user is the one that the engine
# takes for the server. To update an image, change its digest.
FROM debian:trixie-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979 AS phones

RUN apt-get update \
 && apt-get install -y --no-install-recommends baresip-core openssl python3 \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --no-create-home tester \
 && mkdir /work && chown tester /work

COPY calltest /opt/calltest
ENV PYTHONPATH=/opt PYTHONDONTWRITEBYTECODE=1 PYTHONUNBUFFERED=1
USER tester
WORKDIR /work
CMD ["sleep", "infinity"]

# From here on it is only for "run.sh --stand-ins": phones that other people have written.
FROM rust:1.91-alpine3.22@sha256:8efbfb788786eeb127adc581394349c5fb567712156e0f8c2e499acadbc23756 AS rsip
WORKDIR /src
COPY stand_ins/rsip ./
RUN cargo build --release --locked

FROM phones AS stand-ins
USER root
# SIPp is under the GPL. It runs in this image, and nothing of it is copied or shipped.
RUN apt-get update \
 && apt-get install -y --no-install-recommends sip-tester \
 && rm -rf /var/lib/apt/lists/*
COPY --from=rsip /src/target/release/rsip /usr/local/bin/
COPY stand_ins/sipp /opt/stand_ins/sipp
USER tester
