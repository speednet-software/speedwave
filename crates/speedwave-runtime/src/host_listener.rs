use std::path::Path;

use anyhow::Context;
use speedwave_fs::{ensure_owner_only_dir, write_restricted_file};

/// Compares two tokens without leaking the position of the first difference.
pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let a = a.as_bytes();
    let b = b.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Binds a host listener on the host bind address, on `preferred_port` or any free port.
pub fn bind_with_retry(
    name: &str,
    preferred_port: Option<u16>,
) -> anyhow::Result<std::net::TcpListener> {
    let attempt = |addr: &str| -> std::io::Result<std::net::TcpListener> {
        match preferred_port {
            Some(p) => std::net::TcpListener::bind((addr, p)),
            None => std::net::TcpListener::bind((addr, 0)),
        }
    };
    let first = crate::compose::host_bind_address()
        .with_context(|| format!("HostBridge '{name}': resolving bind address"))?;
    match attempt(&first) {
        Ok(l) => Ok(l),
        Err(e) if e.kind() == std::io::ErrorKind::AddrNotAvailable => {
            log::warn!(
                "HostBridge '{name}': bind on {first} returned EADDRNOTAVAIL; \
                 invalidating host_addressing cache and retrying"
            );
            crate::compose::invalidate_host_addressing_cache();
            let second = crate::compose::host_bind_address()
                .with_context(|| format!("HostBridge '{name}': re-resolving bind address"))?;
            attempt(&second).with_context(|| match preferred_port {
                Some(p) => format!("HostBridge '{name}': preferred_port {p} unavailable"),
                None => format!("HostBridge '{name}': bind on {second}:0 failed after retry"),
            })
        }
        Err(e) => Err(anyhow::Error::from(e)).with_context(|| match preferred_port {
            Some(p) => format!("HostBridge '{name}': preferred_port {p} unavailable"),
            None => format!("HostBridge '{name}': bind on {first}:0 failed"),
        }),
    }
}

/// Reads the token at `path`, or creates it there; a fresh token without a path.
pub fn load_or_create_persistent_token(path: Option<&Path>) -> anyhow::Result<String> {
    let Some(p) = path else {
        return Ok(uuid::Uuid::new_v4().to_string());
    };
    if p.exists() {
        let raw = std::fs::read_to_string(p)
            .with_context(|| format!("read persistent token at {}", p.display()))?;
        let token = raw.trim().to_string();
        if uuid::Uuid::parse_str(&token).is_ok() {
            return Ok(token);
        }
        log::warn!(
            target: "host_bridge",
            "persistent token at {} is not a UUID; regenerating",
            p.display()
        );
    }
    let token = uuid::Uuid::new_v4().to_string();
    if let Some(parent) = p.parent() {
        ensure_owner_only_dir(parent)
            .with_context(|| format!("ensure 0700 on {}", parent.display()))?;
    }
    write_restricted_file(p, &token)
        .with_context(|| format!("write persistent token to {}", p.display()))?;
    Ok(token)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_time_eq_basic_cases() {
        assert!(constant_time_eq("abc", "abc"));
        assert!(!constant_time_eq("abc", "abd"));
        assert!(!constant_time_eq("abc", "ab"));
        assert!(!constant_time_eq("ab", "abc"));
        assert!(constant_time_eq("", ""));
    }
}
