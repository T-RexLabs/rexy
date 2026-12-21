//! Filter the actual socket destinations used by the HTTP client.
use std::{
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs},
};

pub(crate) fn resolve(host: &str) -> io::Result<Vec<SocketAddr>> {
    let addresses: Vec<_> = host
        .to_socket_addrs()?
        .filter(|address| public(address.ip()))
        .collect();
    if addresses.is_empty() {
        return Err(io::Error::other("The approved host has no public address"));
    }
    Ok(addresses)
}

fn public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => public_v4(address),
        IpAddr::V6(address) => {
            let ranges = address.segments();
            (ranges[0] & 0xe000) == 0x2000
                && ranges[0] != 0x2002
                && !(ranges[0] == 0x2001 && (ranges[1] < 0x0200 || ranges[1] == 0x0db8))
                && ranges[0] != 0x3fff
        }
    }
}

fn public_v4(address: Ipv4Addr) -> bool {
    let [a, b, c, _] = address.octets();
    !address.is_private()
        && !address.is_loopback()
        && !address.is_link_local()
        && !address.is_documentation()
        && !address.is_broadcast()
        && !matches!(
            (a, b, c),
            (0 | 224..=255, _, _)
                | (100, 64..=127, _)
                | (192, 0, 0..=8 | 170 | 171)
                | (192, 88, 99)
                | (198, 18 | 19, _)
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_public_socket_addresses_are_eligible() -> io::Result<()> {
        assert!(public("1.1.1.1".parse().map_err(io::Error::other)?));
        assert!(public(
            "2606:4700:4700::1111".parse().map_err(io::Error::other)?
        ));
        assert!(resolve("127.0.0.1:80").is_err());
        for local in [
            "127.0.0.1",
            "10.1.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "192.0.0.8",
            "198.18.0.1",
            "192.168.3.4",
            "fe80::1",
            "2002:7f00:1::",
            "::1",
            "fc00::2",
            "::ffff:127.0.0.1",
        ] {
            assert!(!public(local.parse().map_err(io::Error::other)?), "{local}");
        }
        Ok(())
    }
}
