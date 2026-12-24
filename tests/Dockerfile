# Softphones and test scripts for the end-to-end call tests. Their user is the one that the engine
# takes for the server. To update the image, change its digest.
FROM debian:trixie-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979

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
