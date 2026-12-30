//! 主机显示给用户抄的地址：`<电脑名>.local` 与当前的 IPv4。

use std::net::Ipv4Addr;

/// 本机在自己网络里的 IPv4，家用网段在前。取不到是空的。
pub fn addresses() -> Vec<Ipv4Addr> {
    let mut out: Vec<Ipv4Addr> = all().into_iter().filter(|a| a.is_private()).collect();
    out.sort_by_key(|a| (rank(*a), *a));
    out.dedup();
    out
}

/// `<电脑名>.local`。取不到、或名字里有不能用在地址里的字符（例如中文）是 `None`。
pub fn local_name() -> Option<String> {
    let full = host_name()?;
    let label = full.split('.').next().unwrap_or_default();
    let plain = !label.is_empty()
        && label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-');
    plain.then(|| format!("{label}.local"))
}

#[cfg(windows)]
fn host_name() -> Option<String> {
    std::env::var("COMPUTERNAME").ok()
}

#[cfg(unix)]
fn host_name() -> Option<String> {
    let mut buf = [0u8; 256];
    // SAFETY: 缓冲区长度如实给出，末尾留一个 0。
    if unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len() - 1) } != 0 {
        return None;
    }
    let end = buf.iter().position(|b| *b == 0)?;
    String::from_utf8(buf[..end].to_vec()).ok()
}

fn rank(a: Ipv4Addr) -> u8 {
    match a.octets()[0] {
        192 => 0,
        10 => 1,
        _ => 2,
    }
}

#[cfg(windows)]
fn all() -> Vec<Ipv4Addr> {
    use std::net::{IpAddr, ToSocketAddrs};
    // 解析自己的计算机名，得到的就是各网卡的地址。
    let Some(name) = std::env::var("COMPUTERNAME").ok().filter(|n| !n.is_empty()) else {
        return Vec::new();
    };
    (name.as_str(), 0)
        .to_socket_addrs()
        .map(|found| {
            found
                .filter_map(|a| match a.ip() {
                    IpAddr::V4(a) => Some(a),
                    IpAddr::V6(_) => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(unix)]
fn all() -> Vec<Ipv4Addr> {
    let mut out = Vec::new();
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: 成功时 `head` 指向系统分配的链表，下面读完用 freeifaddrs 释放一次。
    if unsafe { libc::getifaddrs(&mut head) } != 0 {
        return out;
    }
    let mut at = head;
    while !at.is_null() {
        // SAFETY: `at` 是链表里的一个节点，释放之前一直有效。
        let i = unsafe { &*at };
        let up = i.ifa_flags & (libc::IFF_UP as libc::c_uint) != 0;
        // 隧道（VPN）的地址另一台连不上。
        let tunnel = i.ifa_flags & (libc::IFF_POINTOPOINT as libc::c_uint) != 0;
        // SAFETY: 非空的 `ifa_addr` 指向按 `sa_family` 解释的地址。
        if up
            && !tunnel
            && !i.ifa_addr.is_null()
            && i32::from(unsafe { (*i.ifa_addr).sa_family }) == libc::AF_INET
        {
            // SAFETY: AF_INET 的地址就是 sockaddr_in。
            let a = unsafe { &*i.ifa_addr.cast::<libc::sockaddr_in>() };
            out.push(Ipv4Addr::from(u32::from_be(a.sin_addr.s_addr)));
        }
        at = i.ifa_next;
    }
    // SAFETY: `head` 来自上面成功的 getifaddrs，只释放这一次。
    unsafe { libc::freeifaddrs(head) };
    out
}
