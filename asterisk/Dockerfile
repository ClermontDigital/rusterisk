# syntax=docker/dockerfile:1@sha256:572cebbc2b15e6f84c077742952674889cb63cd5e9b80abdffcbe587b6f19183

# Debian 13, pinned by digest. Security updates come from rebuilding with a
# newer digest.
ARG DEBIAN=debian:trixie-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979


# --- Build Asterisk ----------------------------------------------------------
FROM ${DEBIAN} AS build

ARG ASTERISK_VERSION=22.12.0
ARG ASTERISK_SHA256=f8b2ba98aac6c4ff3376bc0a2868bea6ed577ca684efb7ec739ae6e8ce6e35e2

# Asterisk bundles pjproject 2.17, which has published vulnerabilities. This is
# the 2.18.x maintenance branch: 2.18 and the security fixes made since. The
# commit hash also verifies what is fetched.
ARG PJPROJECT_VERSION=2.18
ARG PJPROJECT_COMMIT=24abb0677caced2713848078e24611a7ce6d1692

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        build-essential \
        bzip2 \
        ca-certificates \
        curl \
        git \
        libedit-dev \
        libjansson-dev \
        libsqlite3-dev \
        libsrtp2-dev \
        libssl-dev \
        libxml2-dev \
        patch \
        pkg-config \
        python3 \
        uuid-dev \
    && rm -rf /var/lib/apt/lists/*

ADD --checksum=sha256:${ASTERISK_SHA256} \
    https://downloads.asterisk.org/pub/telephony/asterisk/releases/asterisk-${ASTERISK_VERSION}.tar.gz \
    /src/asterisk.tar.gz

# Put pjproject in the download cache under the name Asterisk looks for, so its
# own build unpacks, patches and links it as usual.
RUN set -eu; \
    mkdir -p /src/cache /src/pjproject; \
    cd /src/pjproject; \
    git init -q; \
    git fetch -q --depth 1 https://github.com/pjsip/pjproject.git "${PJPROJECT_COMMIT}"; \
    test "$(git rev-parse FETCH_HEAD)" = "${PJPROJECT_COMMIT}"; \
    git fsck --no-dangling FETCH_HEAD; \
    git archive --prefix="pjproject-${PJPROJECT_VERSION}/" FETCH_HEAD \
        | bzip2 > "/src/cache/pjproject-${PJPROJECT_VERSION}.tar.bz2"; \
    rm -rf /src/pjproject

# How many compilers to run at once. Three keeps a laptop usable.
ARG JOBS=3

# Everything below is one layer, so that the source and object files, about
# 1 GB, are never stored. Only /out is kept. Changing the configuration or the
# entrypoint does not run this again.
#
# pjproject: Asterisk's patches numbered 0010 and up are already in 2.18. The
# 0000 patches still apply, and configure stops if one does not.
#
# Compiler flags: Debian's hardening flags for this architecture.
#
# Prompts and documentation go to /usr/share/asterisk, not /var/lib/asterisk.
# That directory is a volume, and a volume would keep the old files after an
# upgrade.
RUN --mount=type=bind,source=build,target=/src/build <<'BUILD'
set -eu

mkdir /src/asterisk
tar -xzf /src/asterisk.tar.gz -C /src/asterisk --strip-components=1

cd /src/asterisk/third-party
sed -i "s/^PJPROJECT_VERSION=.*/PJPROJECT_VERSION=${PJPROJECT_VERSION}/" versions.mak
rm pjproject/pjproject-*.md5 pjproject/patches/00[1-9]*.patch
ls pjproject/patches/0000-*.patch
(cd /src/cache && md5sum "pjproject-${PJPROJECT_VERSION}.tar.bz2") \
    > "pjproject/pjproject-${PJPROJECT_VERSION}.tar.bz2.md5"

cd /src/asterisk
export CFLAGS="$(dpkg-buildflags --get CFLAGS | sed 's/-g //')"
export CXXFLAGS="$(dpkg-buildflags --get CXXFLAGS | sed 's/-g //')"
export LDFLAGS="$(dpkg-buildflags --get LDFLAGS) -Wl,-z,now"
./configure \
    --prefix=/usr \
    --libdir=/usr/lib \
    --sysconfdir=/etc \
    --localstatedir=/var \
    --with-externals-cache=/src/cache \
    --with-pjproject-bundled \
    --with-ssl \
    --with-srtp

make menuselect.makeopts
/src/build/modules.sh select /src/build/modules.list
make -j"${JOBS}" DEBUG= ASTDATADIR=/usr/share/asterisk
make install DEBUG= ASTDATADIR=/usr/share/asterisk DESTDIR=/out
/src/build/modules.sh check /src/build/modules.list /out/usr/lib/asterisk/modules

strip --strip-unneeded \
    /out/usr/sbin/asterisk \
    /out/usr/lib/libasterisk*.so.* \
    /out/usr/lib/asterisk/modules/*.so

cd /
rm -rf /src/asterisk
BUILD


# --- Final image -------------------------------------------------------------
FROM ${DEBIAN} AS runtime

ARG ASTERISK_VERSION=22.12.0
ARG PJPROJECT_COMMIT=24abb0677caced2713848078e24611a7ce6d1692
LABEL org.opencontainers.image.title="Rusterisk PBX" \
      org.opencontainers.image.source="https://github.com/ClermontDigital/rusterisk" \
      rusterisk.asterisk.version="${ASTERISK_VERSION}" \
      rusterisk.pjproject.commit="${PJPROJECT_COMMIT}"

RUN apt-get update \
    && apt-get upgrade -y \
    && apt-get install -y --no-install-recommends \
        libedit2 \
        libjansson4 \
        libsqlite3-0 \
        libsrtp2-1 \
        libssl3t64 \
        libuuid1 \
        libxml2 \
        tzdata \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --gid 10000 rusterisk \
    && useradd --uid 10002 --gid 10000 --no-create-home \
        --home-dir /var/lib/asterisk --shell /usr/sbin/nologin asterisk

COPY --from=build /out/usr/sbin/asterisk /usr/sbin/
COPY --from=build /out/usr/lib/ /usr/lib/
COPY --from=build /out/usr/share/asterisk/ /usr/share/asterisk/

RUN set -eu; \
    ldconfig; \
    if ldd /usr/sbin/asterisk /usr/lib/asterisk/modules/*.so | grep 'not found'; then exit 1; fi; \
    install -d -o 10002 -g 10000 -m 0750 \
        /run/asterisk /var/lib/asterisk /var/spool/asterisk; \
    install -d -o 10001 -g 10000 -m 2750 /etc/asterisk/generated; \
    ln -sfn /run/asterisk/localtime /etc/localtime

COPY config/ /etc/asterisk/
COPY docker-entrypoint.sh /usr/local/bin/
RUN --mount=type=bind,target=/src \
    /src/tests/check-dialplan.sh /src/check-dialplan.sh /etc/asterisk/extensions.conf \
    && /src/tests/entrypoint.sh /usr/local/bin/docker-entrypoint.sh

USER 10002:10000
WORKDIR /var/lib/asterisk

# SIP and WebSocket. RTP uses UDP 10000 to 11999, which is too many ports to
# publish: use host networking instead. AMI (5038) must never be published.
EXPOSE 5060/udp 8088/tcp

STOPSIGNAL SIGTERM
ENTRYPOINT ["docker-entrypoint.sh"]
