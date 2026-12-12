use std::io;
use std::net::Ipv4Addr;

#[derive(Debug, thiserror::Error)]
#[error("Selected LAN address is not currently eligible.")]
pub(super) struct Unavailable;

fn eligible(ip: Ipv4Addr, flags: u32) -> bool {
    ip.is_private()
        && flags & libc::IFF_UP as u32 != 0
        && flags & libc::IFF_BROADCAST as u32 != 0
        && flags & (libc::IFF_LOOPBACK | libc::IFF_POINTOPOINT) as u32 == 0
}

pub(super) fn selected(ip: Ipv4Addr, addresses: &[Ipv4Addr]) -> bool {
    ip.is_private() && addresses.contains(&ip)
}

pub(super) fn addresses() -> io::Result<Vec<Ipv4Addr>> {
    let mut head = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut head) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let mut result = Vec::new();
    let mut current = head;
    while !current.is_null() {
        unsafe {
            let entry = &*current;
            if !entry.ifa_addr.is_null() && (*entry.ifa_addr).sa_family as i32 == libc::AF_INET {
                let addr = &*(entry.ifa_addr as *const libc::sockaddr_in);
                let ip = Ipv4Addr::from(addr.sin_addr.s_addr.to_ne_bytes());
                if eligible(ip, entry.ifa_flags) {
                    result.push(ip);
                }
            }
            current = entry.ifa_next;
        }
    }
    unsafe { libc::freeifaddrs(head) };
    result.sort_unstable();
    result.dedup();
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filters_interfaces() {
        let up = (libc::IFF_UP | libc::IFF_BROADCAST) as u32;
        assert!(eligible(Ipv4Addr::new(192, 168, 1, 2), up));
        for ip in [
            Ipv4Addr::LOCALHOST,
            Ipv4Addr::new(100, 64, 0, 1),
            Ipv4Addr::UNSPECIFIED,
        ] {
            assert!(!eligible(ip, up));
        }
        assert!(!eligible(Ipv4Addr::new(10, 0, 0, 1), 0));
        assert!(!eligible(
            Ipv4Addr::new(10, 0, 0, 1),
            up | libc::IFF_POINTOPOINT as u32
        ));
        assert!(!selected(
            Ipv4Addr::new(10, 0, 0, 2),
            &[Ipv4Addr::new(10, 0, 0, 1)]
        ));
    }
}
