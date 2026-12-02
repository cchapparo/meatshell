//! Country-only ip2region XDB files bundled into the desktop binary. Lookup
//! uses the SSH destination literal, so listing proxied sessions cannot leak DNS.
use crate::config::{Session, SessionKind};
use std::net::IpAddr;

const V4: &[u8] = include_bytes!("../../assets/ip2region/country-v4.xdb");
const V6: &[u8] = include_bytes!("../../assets/ip2region/country-v6.xdb");

fn country_code(host: &str) -> Option<&'static str> {
    let host = host.trim();
    let host = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    let ip = host.parse::<IpAddr>().ok()?.to_canonical();
    let (db, width, prefix, key) = match ip {
        IpAddr::V4(ip) => (V4, 4, u32::from(ip) >> 16, u128::from(u32::from(ip))),
        IpAddr::V6(ip) => (V6, 16, (u128::from(ip) >> 112) as u32, u128::from(ip)),
    };
    // XDB's /16 vector table stores inclusive pointers to segment records.
    let vector = 256 + prefix as usize * 8;
    let pointer = |pos| Some(u32::from_le_bytes(db.get(pos..pos + 4)?.try_into().ok()?) as usize);
    let start = pointer(vector)?;
    let end = pointer(vector + 4)?;
    if start == 0 || end < start {
        return None;
    }
    let stride = width * 2 + 6;
    let address = |pos| match ip {
        IpAddr::V4(_) => Some(pointer(pos)? as u128),
        IpAddr::V6(_) => Some(u128::from_be_bytes(db.get(pos..pos + 16)?.try_into().ok()?)),
    };
    let mut lo = 0;
    let mut hi = (end - start) / stride + 1;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let pos = start + mid * stride;
        if key < address(pos)? {
            hi = mid;
        } else if key > address(pos + width)? {
            lo = mid + 1;
        } else {
            let data = pos + width * 2;
            if db.get(data..data + 2)? != 2u16.to_le_bytes() {
                return None;
            }
            let offset = pointer(data + 2)?;
            let code = db.get(offset..offset + 2)?;
            return code
                .iter()
                .all(u8::is_ascii_uppercase)
                .then(|| std::str::from_utf8(code).ok())
                .flatten();
        }
    }
    None
}

pub(super) fn flag(session: &Session) -> slint::Image {
    if session.kind != SessionKind::Ssh {
        return Default::default();
    }
    country_code(&session.host)
        .and_then(|code| {
            let emoji: String = code
                .bytes()
                .filter_map(|b| char::from_u32(0x1f1e6 + u32::from(b - b'A')))
                .collect();
            crate::terminal::twemoji_image(&emoji)
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn embedded_ip2region_handles_address_families_and_unmapped_hosts() {
        for (ip, code) in [
            ("8.8.8.8", "US"),
            ("[::ffff:8.8.8.8]", "US"),
            ("240e:3b7:3273:51d0:cd38:8ae1:e3c0:b708", "CN"),
            ("1.32.192.0", "HK"),
            ("1.32.206.255", "HK"),
        ] {
            assert_eq!(country_code(ip), Some(code), "{ip}");
        }
        for host in [
            "10.0.0.1",
            "127.0.0.1",
            "::1",
            "fd00::1",
            "server.example",
            "",
        ] {
            assert_eq!(country_code(host), None, "{host}");
        }
    }
}
