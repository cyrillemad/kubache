use std::net::IpAddr;

use dist_format::Platform;
use kubache_gate::ratelimit::RateLimiter;
use kubache_gate::ticket::{ReplayGuard, TICKET_TTL_SECS, TicketError, TicketSigner};

const NOW: i64 = 1_800_000_000;

fn signer() -> TicketSigner {
    TicketSigner::new([7u8; 32])
}

#[test]
fn issue_verify_roundtrip() {
    let t = signer().issue("Steve_1", "build-42", Platform::MacosArm64, NOW);
    assert!(!t.contains('='));
    let c = signer().verify(&t, NOW + 5).unwrap();
    assert_eq!(c.nick, "Steve_1");
    assert_eq!(c.build, "build-42");
    assert_eq!(c.platform, Platform::MacosArm64);
    assert_eq!(c.exp, NOW + TICKET_TTL_SECS);
    assert_eq!(c.nonce.len(), 32);
    assert!(c.nonce.bytes().all(|b| b.is_ascii_hexdigit()));
    let t2 = signer().issue("Steve_1", "build-42", Platform::MacosArm64, NOW);
    assert_ne!(t, t2, "nonce must differ");
}

#[test]
fn expired_after_120s() {
    let t = signer().issue("Steve_1", "b", Platform::WindowsX64, NOW);
    assert!(signer().verify(&t, NOW + 120).is_ok());
    assert_eq!(signer().verify(&t, NOW + 121), Err(TicketError::Expired));
}

#[test]
fn tampered_rejected() {
    let t = signer().issue("Steve_1", "b", Platform::WindowsX64, NOW);
    let (body, mac) = t.split_once('.').unwrap();
    let mut flipped = body.to_string();
    let last = flipped.pop().unwrap();
    flipped.push(if last == 'A' { 'B' } else { 'A' });
    assert_eq!(signer().verify(&format!("{flipped}.{mac}"), NOW), Err(TicketError::Bad));
    assert_eq!(signer().verify(&format!("{body}.AAAA"), NOW), Err(TicketError::Bad));
    assert_eq!(signer().verify(body, NOW), Err(TicketError::Bad));
    assert_eq!(signer().verify("", NOW), Err(TicketError::Bad));
    assert_eq!(signer().verify(&"x".repeat(100_000), NOW), Err(TicketError::Bad));
}

#[test]
fn other_secret_rejected() {
    let t = signer().issue("Steve_1", "b", Platform::WindowsX64, NOW);
    assert_eq!(TicketSigner::new([8u8; 32]).verify(&t, NOW), Err(TicketError::Bad));
}

#[test]
fn replay_detected() {
    let g = ReplayGuard::new();
    assert!(g.check_and_store("aa", NOW + 120, NOW));
    assert!(!g.check_and_store("aa", NOW + 120, NOW + 1));
    assert!(g.check_and_store("bb", NOW + 120, NOW + 1));
    assert_eq!(g.len(), 2);
    // after expiry the entries are pruned from memory
    assert!(g.check_and_store("cc", NOW + 500, NOW + 200));
    assert_eq!(g.len(), 1);
}

#[test]
fn ratelimit_backoff() {
    let ip: IpAddr = "203.0.113.9".parse().unwrap();
    let other: IpAddr = "203.0.113.10".parse().unwrap();
    let rl = RateLimiter::new();
    assert_eq!(rl.check(ip, NOW), Ok(()));
    for (n, block) in [(1u32, 1u64), (2, 2), (3, 4)] {
        let at = NOW + 100 * n as i64;
        rl.fail(ip, at);
        assert_eq!(rl.check(ip, at), Err(block), "after failure {n}");
        assert_eq!(rl.check(ip, at + block as i64 - 1), Err(1));
        assert_eq!(rl.check(ip, at + block as i64), Ok(()));
    }
    assert_eq!(rl.check(other, NOW), Ok(()));
    for i in 4..=10 {
        rl.fail(ip, NOW + 1000 + i);
    }
    assert_eq!(rl.check(ip, NOW + 1010), Err(60));
    rl.fail(ip, NOW + 1010);
    assert_eq!(rl.check(ip, NOW + 1010), Err(60));
    rl.success(ip);
    assert_eq!(rl.check(ip, NOW + 1010), Ok(()));
    rl.fail(ip, NOW + 1010);
    assert_eq!(rl.check(ip, NOW + 1010), Err(1));
}
