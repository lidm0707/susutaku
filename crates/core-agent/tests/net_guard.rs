#![allow(clippy::unwrap_used)] // tests: unwrap is the assertion tool

use core_agent::toolcall::fetch::{fetch, url_host};
use core_agent::toolcall::net_guard::{
    BLOCKED_MESSAGE, host_blocked, is_public_ip, resolve_public,
};

#[test]
fn internal_hosts_are_blocked() {
    for host in [
        "localhost",
        "api.localhost",
        "127.0.0.1",
        "10.1.2.3",
        "172.16.0.1",
        "192.168.1.1",
        "169.254.169.254",
        "100.64.0.1",
        "0.0.0.0",
        "::1",
        "fd00::1",
        "fe80::1",
        "::ffff:127.0.0.1",
        "metadata.google.internal",
        "printer.local",
        "postgres",
        "",
    ] {
        assert!(host_blocked(host), "{host:?} must be blocked");
    }
}

#[test]
fn public_hosts_pass() {
    for host in [
        "github.com",
        "api.github.com",
        "1.1.1.1",
        "2606:4700:4700::1111",
    ] {
        assert!(!host_blocked(host), "{host:?} must pass");
    }
    assert!(is_public_ip("8.8.8.8".parse().unwrap()));
    assert!(!is_public_ip("127.0.0.1".parse().unwrap()));
}

#[test]
fn resolver_drops_internal_addresses() {
    let err = resolve_public("127.0.0.1:80").unwrap_err();
    assert_eq!(err.to_string(), BLOCKED_MESSAGE);
}

#[test]
fn fetch_refuses_internal_urls_before_connecting() {
    for url in [
        "http://localhost:8991/api/auth/users",
        "http://169.254.169.254/latest/meta-data/",
        "http://evil.com@127.0.0.1/",
        "http://[::1]:5434/",
    ] {
        assert_eq!(fetch(url).unwrap_err(), BLOCKED_MESSAGE, "{url}");
    }
    assert_eq!(
        url_host("http://evil.com@127.0.0.1/").as_deref(),
        Some("127.0.0.1")
    );
}
