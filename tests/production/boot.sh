#!/bin/sh
# Runs at every start of the box, as a machine does when the power comes on.
# From here on there is no way out: only the office and the internet below.
#
#   office    192.168.50.0/24      desk phones
#   internet  203.0.113.0/24       everyone else, and the certificate authority
#             2001:db8:50::/63
ip link set eth0 down
ip addr flush dev eth0

# Hand the limits on to the containers. This fails while a process is still in
# the top group, and "docker exec" puts one there.
mkdir -p /sys/fs/cgroup/init
for _ in $(seq 50); do
    xargs -rn1 < /sys/fs/cgroup/cgroup.procs > /sys/fs/cgroup/init/cgroup.procs 2> /dev/null
    sed 's/ / +/g; s/^/+/' /sys/fs/cgroup/cgroup.controllers 2> /dev/null \
        > /sys/fs/cgroup/cgroup.subtree_control && break
    sleep 0.2
done 2> /dev/null

sysctl -qw net.ipv6.conf.all.disable_ipv6=0 net.ipv6.conf.default.disable_ipv6=0
for network in office internet; do
    ip netns add $network
    ip netns exec $network sysctl -qw net.ipv4.ip_forward=0 net.ipv6.conf.all.disable_ipv6=0 \
        net.ipv6.conf.default.disable_ipv6=0
    ip -n $network link set lo up
done
ip link add lan type veth peer name lan netns office
ip link add wan type veth peer name wan netns internet
ip addr add 192.168.50.10/24 dev lan
ip addr add 203.0.113.10/24 dev wan
ip addr add 2001:db8:50::10/64 dev wan nodad
ip -n office addr add 192.168.50.20/24 dev lan
ip -n internet addr add 203.0.113.20/24 dev wan
ip -n internet addr add 2001:db8:50::20/64 dev wan nodad
ip link set lan up
ip link set wan up
ip -n office link set lan up
ip -n internet link set wan up
ip route add default via 203.0.113.20
ip -n internet route add default via 203.0.113.10
ip -n office route add default via 192.168.50.10      # so it can also try Docker's network
# More people on the internet. They are not on "wan", because the phone would use
# all addresses that it finds there. The first IPv6 address is in the same network
# of 2^64 as the one above, as if they were one customer. The other is not.
for address in 203.0.113.101 203.0.113.102 203.0.113.103 203.0.113.104 203.0.113.105 \
    203.0.113.106 203.0.113.107 203.0.113.108 203.0.113.109 203.0.113.110 203.0.113.111; do
    ip -n internet addr add $address/32 dev lo
done
for address in 2001:db8:50:0:1:2:3:4 2001:db8:50:1::1; do
    ip -n internet addr add $address/128 dev lo nodad
    ip route add $address/128 via 2001:db8:50::20
done

# Every name leads to the site, except the authority's own.
on_the_internet() { ip netns exec internet "$@"; }
echo nameserver 203.0.113.20 > /etc/resolv.conf
on_the_internet pebble-challtestsrv -dns01 203.0.113.20:53 -management 127.0.0.1:8055 \
    -defaultIPv4 203.0.113.10 -defaultIPv6 "" -http01 "" -https01 "" -tlsalpn01 "" -doh "" \
    > /var/log/names.log 2>&1 &
until on_the_internet curl -fsS http://127.0.0.1:8055/add-a \
    -d '{"host": "authority.test.", "addresses": ["203.0.113.20"]}' > /dev/null 2>&1; do sleep 0.2; done
PEBBLE_VA_NOSLEEP=1 PEBBLE_WFE_NONCEREJECT=0 on_the_internet \
    pebble -config /site/authority.json -dnsserver 203.0.113.20:53 > /var/log/authority.log 2>&1 &
# Adds TLS for the phone, which cannot do that itself.
on_the_internet socat TCP-LISTEN:9443,bind=127.0.0.1,reuseaddr,fork \
    OPENSSL:203.0.113.10:443,verify=0,snihost=pbx.test > /var/log/socat.log 2>&1 &

if grep -q ENABLED=yes /etc/ufw/ufw.conf; then ufw --force enable; fi
dockerd > /var/log/dockerd.log 2>&1 &
until docker info > /dev/null 2>&1; do sleep 1; done
[ ! -f /site/ready ] || /site/compose up --detach --no-build --pull never
touch /run/booted
wait
