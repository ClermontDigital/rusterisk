#!/bin/sh
# Make a new Debian container into the box. tests/production.sh runs this in it,
# once, and says what is downloaded from where.
#
#   setup.sh SERVER_IMAGE ASTERISK_IMAGE PROXY_IMAGE
set -eu
export DEBIAN_FRONTEND=noninteractive

download() {   # URL FILE SHA256
    curl -fsSL --retry 2 --max-time 300 "$1" -o "$2"
    echo "$3  $2" | sha256sum -c --quiet
}

apt-get -qq update
apt-get -qq install -y --no-install-recommends baresip-core ca-certificates curl iproute2 iptables \
    openssl procps python3 socat ufw > /dev/null
download https://download.docker.com/linux/debian/gpg /etc/apt/keyrings/docker.asc \
    1500c1f56fa9e26b9b8f42452a553675796ade0807cdce11975eb98170b3a570
echo "deb [signed-by=/etc/apt/keyrings/docker.asc] https://download.docker.com/linux/debian trixie stable" \
    > /etc/apt/sources.list.d/docker.list
apt-get -qq update
apt-get -qq install -y --no-install-recommends docker-ce docker-ce-cli containerd.io docker-compose-plugin > /dev/null
rm -rf /var/lib/apt/lists /var/cache/apt

arch=$(dpkg --print-architecture)
case $arch in
    arm64) pebble=1dc8fa9b1dd68529eb62fe685d3a40d5929cea8a17fefbff0940aed0901a1a47
           names=3e8af6b09afbe06f8274caeeabccf4972fd433226d6592e6cc7bf90006cc1982 ;;
    amd64) pebble=7e33cf3e426b67e9e647c44e8cc91683caa8ab331f7a99e5e27fcee291c4c7e2
           names=00b2c5ef525cd8ad56cda898a7cac6169a10b0fd3f2a7456fe0cec92e7b36cb6 ;;
    *) echo "No checksum for $arch"; exit 1 ;;
esac
get() {   # PROGRAM SHA256
    download "https://github.com/letsencrypt/pebble/releases/download/v2.10.3/$1-linux-$arch.tar.gz" /tmp/program "$2"
    tar -xzf /tmp/program -C /tmp
    install "/tmp/$1-linux-$arch/linux/$arch/$1" /usr/local/bin/
}
get pebble "$pebble"
get pebble-challtestsrv "$names"

# Docker's own images do the same: not every kernel has the newer tables.
if ! iptables -nL > /dev/null 2>&1; then
    echo "This kernel needs the older iptables"
    update-alternatives --set iptables /usr/sbin/iptables-legacy > /dev/null
    update-alternatives --set ip6tables /usr/sbin/ip6tables-legacy > /dev/null
fi

# What only the tests need: a certificate authority, and stand-ins.
cp -R /box/site /site
openssl req -x509 -newkey rsa:2048 -nodes -days 30 -subj /CN=authority.test \
    -addext subjectAltName=DNS:authority.test,IP:203.0.113.20 -keyout /site/authority.key \
    -out /site/authority.crt 2> /dev/null

# The site, as "rusterisk install" will make it.
mkdir -p /etc/rusterisk/certificate /etc/rusterisk/push /opt/rusterisk
cp -R /box/release/. /opt/rusterisk
cat > /etc/rusterisk/site.env << CONF
RUSTERISK_NAME=pbx.test
RUSTERISK_TIMEZONE=Australia/Brisbane
RUSTERISK_EXTERNAL_ADDRESS=203.0.113.10
RUSTERISK_LOCAL_NETS=192.168.50.0/24
RUSTERISK_ACME_URL=https://authority.test:4000/dir
CONF
cat > /etc/rusterisk/state << CONF
RUSTERISK_DATA=first
RUSTERISK_SERVER_IMAGE=$1
RUSTERISK_ASTERISK_IMAGE=$2
RUSTERISK_PROXY_IMAGE=$3
CONF

# Stands in for SIP_PERMIT, which Asterisk's entrypoint does not know yet.
cp /opt/rusterisk/asterisk/config/pjsip.conf /site/pjsip.conf
cat >> /site/pjsip.conf << 'CONF'

[private-only]
type = acl
deny = 0.0.0.0/0
permit = 127.0.0.1/32
permit = 10.0.0.0/8
permit = 172.16.0.0/12
permit = 192.168.0.0/16
CONF
chmod -R a+rX /site /opt/rusterisk

# From now on the container starts this. It waits for the file.
install /box/boot.sh /boot.tmp
mv /boot.tmp /boot.sh
