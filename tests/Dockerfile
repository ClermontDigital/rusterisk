# Softphones and test scripts for the end-to-end call tests. Their user is the one that the engine
# takes for the server.
FROM debian:trixie-slim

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
