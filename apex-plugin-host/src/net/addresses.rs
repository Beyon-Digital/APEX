//! A permitted name must not be a way into the local network, so what it resolves to is checked.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Whether an address is ordinary public unicast.
pub(crate) fn is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => is_public_v4(address),
        IpAddr::V6(address) => is_public_v6(address),
    }
}

fn is_public_v4(address: Ipv4Addr) -> bool {
    let [a, b, c, _] = address.octets();
    let special = a == 0
        // Multicast, reserved and broadcast.
        || a >= 224
        || address.is_private()
        || address.is_loopback()
        || address.is_link_local()
        || address.is_documentation()
        // Shared address space of carrier NAT.
        || (a == 100 && (64..128).contains(&b))
        // Protocol assignments, 6to4 relays and benchmarking.
        || (a == 192 && b == 0 && c == 0)
        || (a == 192 && b == 88 && c == 99)
        || (a == 198 && (b == 18 || b == 19));
    !special
}

fn is_public_v6(address: Ipv6Addr) -> bool {
    let parts = address.segments();
    // The well known NAT64 prefix is as public as the IPv4 address inside it.
    if parts[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        let [.., a, b, c, d] = address.octets();
        return is_public_v4(Ipv4Addr::new(a, b, c, d));
    }
    // Only global unicast, which leaves out loopback, link local, unique local and the rest.
    let global = parts[0] & 0xe000 == 0x2000;
    // Within it: protocol assignments (Teredo among them), documentation and 6to4.
    let special = (parts[0] == 0x2001 && (parts[1] < 0x200 || parts[1] == 0x0db8))
        || parts[0] == 0x2002
        || (parts[0] == 0x3fff && parts[1] < 0x1000);
    global && !special
}

/// The addresses a request for `host` may connect to. `loopback` allows this machine, and only for
/// a loopback name.
pub(crate) fn allowed(host: &str, mut found: Vec<IpAddr>, loopback: bool) -> Vec<IpAddr> {
    if host == "localhost" {
        found.retain(|address| loopback && address.is_loopback());
    } else {
        found.retain(|address| is_public(*address));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn public_addresses() {
        for address in ["1.1.1.1", "93.184.216.34", "2606:4700:4700::1111"] {
            assert!(is_public(ip(address)), "{address}");
        }
    }

    #[test]
    fn everything_local_or_special_is_not_public() {
        for address in [
            "0.0.0.0",
            "0.1.2.3",
            "10.0.0.1",
            "100.64.0.1",
            "127.0.0.1",
            "127.8.8.8",
            "169.254.169.254",
            "172.16.0.1",
            "172.31.255.255",
            "192.0.0.8",
            "192.0.2.1",
            "192.168.1.1",
            "198.18.0.1",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "::127.0.0.1",
            "64:ff9b::7f00:1",
            "64:ff9b:1::1",
            "100::1",
            "2001::1",
            "2001:db8::1",
            "2002:7f00:1::1",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "fec0::1",
            "ff02::1",
        ] {
            assert!(!is_public(ip(address)), "{address}");
        }
    }

    #[test]
    fn a_public_name_pointing_inwards_gets_nothing() {
        let rebound = vec![ip("127.0.0.1"), ip("192.168.0.1")];
        assert!(allowed("api.acme.example", rebound.clone(), false).is_empty());
        assert!(allowed("api.acme.example", rebound, true).is_empty());
        let mixed = vec![ip("10.0.0.1"), ip("1.1.1.1")];
        assert_eq!(allowed("api.acme.example", mixed, true), [ip("1.1.1.1")]);
    }

    #[test]
    fn localhost_reaches_this_machine_only_when_allowed() {
        let found = vec![ip("::1"), ip("127.0.0.1"), ip("192.168.0.1")];
        assert!(allowed("localhost", found.clone(), false).is_empty());
        assert_eq!(
            allowed("localhost", found, true),
            [ip("::1"), ip("127.0.0.1")]
        );
    }
}
