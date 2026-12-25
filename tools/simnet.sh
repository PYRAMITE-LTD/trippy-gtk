#!/bin/sh
# Run a command within a simulated network, as root of a user namespace. This allows for testing
# without privileges and without access to the internet:
#
#   tools/simnet.sh target/debug/trippy-gtk 128.250.1.1
#
# The route has six hops with addresses from around the world. The third one is one of two
# routers, chosen for each flow, which `--udp -R dublin` can tell apart. Hops add latency if the
# kernel has the sch_netem module loaded.
set -eu
if [ "${1:-}" != --inside ]; then
    exec unshare -rnm "$0" --inside "$@"
fi
shift
mount -t tmpfs tmpfs /run/netns 2>/dev/null || { mount -t tmpfs tmpfs /run; mkdir -p /run/netns; }

router() {
    ip netns add "$1"
    ip -n "$1" link set lo up
    ip netns exec "$1" sysctl -qw net.ipv4.ip_forward=1 net.ipv4.conf.all.rp_filter=0 \
        net.ipv4.conf.default.rp_filter=0 net.ipv4.fib_multipath_hash_policy=1 \
        net.ipv4.icmp_ratelimit=0 net.ipv4.icmp_msgs_per_sec=100000
}

# link <from> <to> <address of the interface on the far side> <delay in ms>
link() {
    ip link add "to-$2" netns "$1" type veth peer name "to-$1" netns "$2"
    ip -n "$2" addr add "$3/32" dev "to-$1"
    ip -n "$1" link set "to-$2" up
    ip -n "$2" link set "to-$1" up
    ip -n "$2" route add 192.168.1.2/32 dev "to-$1" 2>/dev/null || true
    ip -n "$2" neigh add 192.168.1.2 lladdr "$(ip netns exec "$1" cat "/sys/class/net/to-$2/address")" dev "to-$1"
    ip netns exec "$2" tc qdisc add dev "to-$1" root netem delay "$4ms" "$(( $4 / 12 + 1 ))ms" 2>/dev/null || true
}
# via <from> <to>: the default route
hop() {
    mac=$(ip netns exec "$2" cat "/sys/class/net/to-$1/address")
    ip -n "$1" neigh add "169.254.0.$3" lladdr "$mac" dev "to-$2"
}

for r in r1 r2 r3 r4 r5 r6 r7; do router $r; done
# The first link starts in the namespace of the command.
ip link set lo up
ip link add to-r1 type veth peer name to-r0 netns r1
ip addr add 192.168.1.2/24 dev to-r1
ip link set to-r1 up
ip -n r1 addr add 192.168.1.1/24 dev to-r0
ip -n r1 link set to-r0 up
ip route add default via 192.168.1.1
link r1 r2 193.0.6.139 9    # Amsterdam
link r2 r3 130.88.1.1 6     # Manchester
link r2 r4 129.132.1.1 7    # Zurich
link r3 r5 128.112.1.1 70   # Princeton
link r4 r5 128.112.2.1 70
link r5 r6 133.11.1.1 85    # Tokyo
link r6 r7 128.250.1.1 40   # Melbourne
hop r1 r2 1; ip -n r1 route add default via 169.254.0.1 dev to-r2 onlink
hop r2 r3 1; hop r2 r4 2
ip -n r2 route add default \
    nexthop via 169.254.0.1 dev to-r3 onlink nexthop via 169.254.0.2 dev to-r4 onlink
for pair in "r3 r5" "r4 r5" "r5 r6" "r6 r7"; do
    from=${pair% *} to=${pair#* }
    hop "$from" "$to" 1
    ip -n "$from" route add default via 169.254.0.1 dev "to-$to" onlink
done
exec "$@"
