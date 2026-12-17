//! Decisions for two host options that change nothing unless they are set.
//!
//! * `voice-call-as-mic` (`Y`/`N`, default `N`, Linux only): a voice call from an authorized
//!   remote-desktop peer is accepted at once, without a prompt at the host. The host keeps
//!   sending its own audio output to the peer, and plays the peer's audio into the PulseAudio
//!   sink named by `voice-call-mic-sink` (default `rustdesk_mic_sink`), which the host's audio
//!   setup loops back into a microphone source for its own applications.
//! * `trusted-ip-no-password` (comma-separated IPs or CIDRs, default empty): a connection that
//!   reached the direct-IP listener from a listed address is authorized without a password.
//!
//! Plain std code with no RustDesk types, so that the decisions can be tested on their own:
//! `rustc --edition 2021 --test src/server/host_policy.rs`.

use std::net::IpAddr;

pub const OPTION_VOICE_CALL_AS_MIC: &str = "voice-call-as-mic";
pub const OPTION_VOICE_CALL_MIC_SINK: &str = "voice-call-mic-sink";
pub const DEFAULT_VOICE_CALL_MIC_SINK: &str = "rustdesk_mic_sink";
pub const OPTION_TRUSTED_IP_NO_PASSWORD: &str = "trusted-ip-no-password";
/// "Y": the connection manager window stays hidden on this host (it still runs).
pub const OPTION_HIDE_CM_WINDOW: &str = "hide-cm-window";

/// A set option is `Y`, as everywhere else in RustDesk. Anything else, empty included, is off.
pub fn option_is_yes(value: &str) -> bool {
    value.trim().eq_ignore_ascii_case("y")
}

/// The sink the peer's voice is played into: the option's value, or the default when unset.
/// A name with a NUL byte cannot reach PulseAudio (its binding panics on one), so it is unset.
pub fn mic_sink_name(option: &str) -> &str {
    match option.trim() {
        name if name.is_empty() || name.contains('\0') => DEFAULT_VOICE_CALL_MIC_SINK,
        name => name,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceCallRequestAction {
    /// Stock behaviour: the person at the host accepts or declines in the connection manager.
    Prompt,
    /// Accept now and take the peer's audio as the host's microphone.
    AcceptAsMic,
    /// The peer hung up.
    Close,
}

/// What a `VoiceCallRequest` leads to. Only a peer that is authorized and controlling the
/// desktop gets the call without a prompt; every other connection type keeps the stock prompt.
pub fn voice_call_request_action(
    as_mic_option: &str,
    authorized: bool,
    remote_desktop: bool,
    is_connect: bool,
) -> VoiceCallRequestAction {
    if !is_connect {
        VoiceCallRequestAction::Close
    } else if authorized && remote_desktop && option_is_yes(as_mic_option) {
        VoiceCallRequestAction::AcceptAsMic
    } else {
        VoiceCallRequestAction::Prompt
    }
}

/// One entry of `trusted-ip-no-password`: an address, and how many of its leading bits a peer
/// address must share with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IpRule {
    addr: IpAddr,
    prefix: u8,
}

/// An IPv4-mapped IPv6 address (`::ffff:a.b.c.d`) is the IPv4 address it carries.
pub fn normalize_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
        ip => ip,
    }
}

impl IpRule {
    /// `a.b.c.d`, `a.b.c.d/n`, an IPv6 address or `v6/n`. A rule that matches every address of
    /// its family (`/0`) is refused: it would let anyone in without a password.
    pub fn parse(entry: &str) -> Option<Self> {
        let entry = entry.trim();
        let (addr, prefix) = match entry.split_once('/') {
            Some((addr, prefix)) => (addr.trim(), Some(prefix.trim())),
            None => (entry, None),
        };
        let addr: IpAddr = addr.parse().ok()?;
        let max = if addr.is_ipv4() { 32 } else { 128 };
        let prefix = match prefix {
            None => max,
            Some(p) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => {
                p.parse::<u8>().ok().filter(|p| *p <= max)?
            }
            Some(_) => return None,
        };
        let rule = match addr {
            // A mapped rule that covers only mapped addresses is the IPv4 rule it describes.
            IpAddr::V6(v6) if prefix >= 96 => match v6.to_ipv4_mapped() {
                Some(v4) => Self {
                    addr: IpAddr::V4(v4),
                    prefix: prefix - 96,
                },
                None => Self { addr, prefix },
            },
            _ => Self { addr, prefix },
        };
        (rule.prefix > 0).then_some(rule)
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        match (self.addr, normalize_ip(ip)) {
            (IpAddr::V4(net), IpAddr::V4(ip)) => same_prefix(
                u32::from(net).into(),
                u32::from(ip).into(),
                32 - self.prefix,
            ),
            (IpAddr::V6(net), IpAddr::V6(ip)) => {
                same_prefix(u128::from(net), u128::from(ip), 128 - self.prefix)
            }
            _ => false,
        }
    }
}

fn same_prefix(a: u128, b: u128, host_bits: u8) -> bool {
    // host_bits < 128: parse refuses a zero prefix.
    (a >> host_bits) == (b >> host_bits)
}

/// The rules in a `trusted-ip-no-password` value, and the entries that are not valid rules.
pub fn parse_trusted_ips(option: &str) -> (Vec<IpRule>, Vec<String>) {
    let mut rules = Vec::new();
    let mut invalid = Vec::new();
    for entry in option.split(',').map(str::trim).filter(|x| !x.is_empty()) {
        match IpRule::parse(entry) {
            Some(rule) => rules.push(rule),
            None => invalid.push(entry.to_owned()),
        }
    }
    (rules, invalid)
}

/// Whether a connection may skip the password. Only a connection to the direct-IP listener
/// passes `direct_peer`: there the address is the TCP peer's own, not one that a rendezvous or
/// relay server reported.
pub fn trusted_ip_allows(option: &str, direct_peer: Option<IpAddr>) -> bool {
    let Some(peer) = direct_peer else {
        return false;
    };
    parse_trusted_ips(option)
        .0
        .iter()
        .any(|rule| rule.contains(peer))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    fn rule(s: &str) -> IpRule {
        IpRule::parse(s).unwrap_or_else(|| panic!("{s} should parse"))
    }

    #[test]
    fn yes_option_is_y_only() {
        for on in ["Y", "y", " Y ", "Y\n"] {
            assert!(option_is_yes(on), "{on:?}");
        }
        for off in ["", "N", "n", "yes", "1", "true", "YY", " "] {
            assert!(!option_is_yes(off), "{off:?}");
        }
    }

    #[test]
    fn mic_sink_defaults_when_unset() {
        assert_eq!(mic_sink_name(""), "rustdesk_mic_sink");
        assert_eq!(mic_sink_name("   "), "rustdesk_mic_sink");
        assert_eq!(mic_sink_name("teams_in"), "teams_in");
        assert_eq!(mic_sink_name(" teams_in "), "teams_in");
        assert_eq!(mic_sink_name("teams\0in"), "rustdesk_mic_sink");
    }

    #[test]
    fn voice_call_accepted_only_for_authorized_remote_desktop_with_option_set() {
        use VoiceCallRequestAction::*;
        assert_eq!(
            voice_call_request_action("Y", true, true, true),
            AcceptAsMic
        );
        assert_eq!(
            voice_call_request_action("y", true, true, true),
            AcceptAsMic
        );
        // Option unset or off: stock prompt.
        assert_eq!(voice_call_request_action("", true, true, true), Prompt);
        assert_eq!(voice_call_request_action("N", true, true, true), Prompt);
        // Not authorized, or not a remote-desktop session: stock prompt.
        assert_eq!(voice_call_request_action("Y", false, true, true), Prompt);
        assert_eq!(voice_call_request_action("Y", true, false, true), Prompt);
        // A hang-up closes whatever the option says.
        for opt in ["Y", "N", ""] {
            for authorized in [true, false] {
                for remote in [true, false] {
                    assert_eq!(
                        voice_call_request_action(opt, authorized, remote, false),
                        Close
                    );
                }
            }
        }
    }

    #[test]
    fn rules_parse() {
        assert_eq!(rule("192.168.1.20"), rule("192.168.1.20/32"));
        assert_eq!(rule(" 100.64.0.0/10 "), rule("100.64.0.0 / 10"));
        assert_eq!(rule("fd7a:115c:a1e0::/48"), rule("fd7a:115c:a1e0::/048"));
        assert_eq!(rule("::1"), rule("::1/128"));
        // A mapped rule that covers only mapped addresses is the IPv4 rule.
        assert_eq!(rule("::ffff:192.168.0.0/112"), rule("192.168.0.0/16"));
        assert_eq!(rule("::ffff:10.1.2.3"), rule("10.1.2.3"));
        for bad in [
            "",
            "abc",
            "192.168.1",
            "192.168.1.300",
            "1.2.3.4/33",
            "1.2.3.4/",
            "1.2.3.4/-1",
            "1.2.3.4/+8",
            "1.2.3.4/8/8",
            "1.2.3.4/x",
            "::1/129",
            "fe80::1%eth0",
            "0.0.0.0/0",
            "10.0.0.0/0",
            "::/0",
            "::ffff:0.0.0.0/96",
        ] {
            assert_eq!(IpRule::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn ipv4_cidr_match() {
        let tailnet = rule("100.64.0.0/10");
        assert!(tailnet.contains(ip("100.106.179.106")));
        assert!(tailnet.contains(ip("100.64.0.0")));
        assert!(tailnet.contains(ip("100.127.255.255")));
        assert!(!tailnet.contains(ip("100.128.0.0")));
        assert!(!tailnet.contains(ip("100.63.255.255")));
        let host = rule("192.168.1.20");
        assert!(host.contains(ip("192.168.1.20")));
        assert!(!host.contains(ip("192.168.1.21")));
        assert!(rule("10.0.0.0/8").contains(ip("10.255.255.255")));
        assert!(rule("1.0.0.0/1").contains(ip("127.0.0.1")));
        assert!(!rule("1.0.0.0/1").contains(ip("128.0.0.1")));
    }

    #[test]
    fn ipv4_mapped_ipv6_peer_matches_ipv4_rules() {
        let lan = rule("192.168.0.0/16");
        assert!(lan.contains(ip("::ffff:192.168.1.20")));
        assert!(lan.contains(IpAddr::V6(Ipv4Addr::new(192, 168, 7, 7).to_ipv6_mapped())));
        assert!(!lan.contains(ip("::ffff:192.169.1.20")));
        // An IPv4-compatible address (no ffff) is a real IPv6 address, not this IPv4 one.
        assert!(!lan.contains(ip("::192.168.1.20")));
        assert!(rule("::ffff:192.168.0.0/112").contains(ip("192.168.4.4")));
        assert_eq!(normalize_ip(ip("::ffff:1.2.3.4")), ip("1.2.3.4"));
        assert_eq!(normalize_ip(ip("1.2.3.4")), ip("1.2.3.4"));
        assert_eq!(normalize_ip(ip("2001:db8::1")), ip("2001:db8::1"));
    }

    #[test]
    fn families_do_not_cross() {
        assert!(!rule("2001:db8::/32").contains(ip("32.1.13.184")));
        assert!(!rule("192.168.0.0/16").contains(ip("2001:db8::1")));
        let v6 = rule("fd7a:115c:a1e0::/48");
        assert!(v6.contains(ip("fd7a:115c:a1e0:ab12::1")));
        assert!(!v6.contains(ip("fd7a:115c:a1e1::1")));
        assert!(rule("::1").contains(IpAddr::V6(Ipv6Addr::LOCALHOST)));
        assert!(!rule("::1").contains(ip("::2")));
        assert!(rule("2000::/3").contains(ip("3fff::1")));
        assert!(!rule("2000::/3").contains(ip("4000::1")));
    }

    #[test]
    fn option_lists_parse_and_report_invalid_entries() {
        let (rules, invalid) = parse_trusted_ips("100.64.0.0/10,192.168.0.0/16");
        assert_eq!(rules, vec![rule("100.64.0.0/10"), rule("192.168.0.0/16")]);
        assert!(invalid.is_empty());
        let (rules, invalid) = parse_trusted_ips(" 10.0.0.1 , ,bogus, 0.0.0.0/0,::1 ,");
        assert_eq!(rules, vec![rule("10.0.0.1"), rule("::1")]);
        assert_eq!(invalid, vec!["bogus".to_owned(), "0.0.0.0/0".to_owned()]);
        assert_eq!(parse_trusted_ips(""), (vec![], vec![]));
        assert_eq!(parse_trusted_ips(" , "), (vec![], vec![]));
    }

    #[test]
    fn trusted_ip_decision() {
        let option = "100.64.0.0/10, 192.168.1.20";
        let tailscale_peer = Some(ip("100.101.102.103"));
        assert!(trusted_ip_allows(option, tailscale_peer));
        assert!(trusted_ip_allows(option, Some(ip("192.168.1.20"))));
        assert!(trusted_ip_allows(option, Some(ip("::ffff:192.168.1.20"))));
        assert!(!trusted_ip_allows(option, Some(ip("192.168.1.21"))));
        assert!(!trusted_ip_allows(option, Some(ip("8.8.8.8"))));
        // Not a direct-IP connection: the address is not the TCP peer's own.
        assert!(!trusted_ip_allows(option, None));
        // Unset, empty, or nothing valid: the password is required, as in stock.
        assert!(!trusted_ip_allows("", tailscale_peer));
        assert!(!trusted_ip_allows("  ", tailscale_peer));
        assert!(!trusted_ip_allows("0.0.0.0/0", tailscale_peer));
        assert!(!trusted_ip_allows("bogus", tailscale_peer));
        // An invalid entry does not disable the valid ones.
        assert!(trusted_ip_allows("bogus,100.64.0.0/10", tailscale_peer));
    }

    #[test]
    fn single_address_option_trusts_only_that_address() {
        // The nuc's setting: one desktop's Tailscale address, no range.
        let option = "100.104.219.37";
        assert!(trusted_ip_allows(option, Some(ip("100.104.219.37"))));
        assert!(trusted_ip_allows(option, Some(ip("::ffff:100.104.219.37"))));
        assert!(!trusted_ip_allows(option, Some(ip("100.104.219.38"))));
        assert!(!trusted_ip_allows(option, Some(ip("192.168.10.5"))));
        assert!(!trusted_ip_allows(
            option,
            Some(ip("::ffff:100.104.219.38"))
        ));
        assert!(!trusted_ip_allows(option, Some(ip("100.104.219.36"))));
        // The same address by ID, through a rendezvous or relay server, still needs a password.
        assert!(!trusted_ip_allows(option, None));
    }
}
