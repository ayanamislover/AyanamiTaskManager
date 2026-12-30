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

/// 「共享」设置里的本地主机名。`gethostname` 不行：没有手工设过时它跟着路由器给的名字走，`.local` 解析不到。
#[cfg(target_os = "macos")]
fn host_name() -> Option<String> {
    use std::ffi::{CStr, c_char, c_void};
    const UTF8: u32 = 0x0800_0100;
    #[link(name = "SystemConfiguration", kind = "framework")]
    unsafe extern "C" {
        fn SCDynamicStoreCopyLocalHostName(store: *const c_void) -> *const c_void;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringGetCString(
            string: *const c_void,
            buffer: *mut c_char,
            size: isize,
            encoding: u32,
        ) -> u8;
        fn CFRelease(object: *const c_void);
    }
    let mut buffer = [0u8; 256];
    // SAFETY: 字符串归本函数（Copy 规则），用完释放；缓冲区长度如实给出，成功时以 0 结尾。
    let read = unsafe {
        let name = SCDynamicStoreCopyLocalHostName(std::ptr::null());
        if name.is_null() {
            return None;
        }
        let size = buffer.len() as isize;
        let read = CFStringGetCString(name, buffer.as_mut_ptr().cast(), size, UTF8);
        CFRelease(name);
        read
    };
    let name = CStr::from_bytes_until_nul(&buffer).ok()?.to_str().ok()?;
    (read != 0 && !name.is_empty()).then(|| name.to_owned())
}

#[cfg(all(unix, not(target_os = "macos")))]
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

#[cfg(all(test, target_os = "macos"))]
mod tests {
    /// 给另一台电脑填的 `<名字>.local` 与系统自己广播的一致。
    #[test]
    fn a_mac_is_named_the_way_it_announces_itself() {
        let out = std::process::Command::new("/usr/sbin/scutil")
            .args(["--get", "LocalHostName"])
            .output()
            .unwrap();
        let announced = String::from_utf8(out.stdout).unwrap();
        assert_eq!(super::host_name().unwrap_or_default(), announced.trim());
    }
}
