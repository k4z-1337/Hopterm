//! Translation between the typed policy and BFE's discriminated unions.
//! WFP numeric conditions, including IPv4 addresses, use host byte order.
//! https://learn.microsoft.com/windows-hardware/drivers/network/filtering-condition-data-types

use super::*;

// One per condition. WFP requires 64-bit integers and masked addresses to
// be passed by pointer, even though smaller integers are passed by value.
#[derive(Clone, Default)]
pub(super) struct Storage {
    luid: u64,
    network: FWP_V4_ADDR_AND_MASK,
}

impl Storage {
    pub(super) fn encode(&mut self, test: Test) -> FWPM_FILTER_CONDITION0 {
        use FWP_CONDITION_VALUE0_0 as Value;
        use Test::*;
        let (field, op, kind, data) = match test {
            External => (
                FWPM_CONDITION_FLAGS,
                FWP_MATCH_FLAGS_NONE_SET,
                FWP_UINT32,
                Value {
                    uint32: FWP_CONDITION_FLAG_IS_LOOPBACK,
                },
            ),
            WrongInterface(n) | WrongNextHop(n) => {
                self.luid = n;
                let field = if matches!(test, WrongNextHop(_)) {
                    FWPM_CONDITION_IP_NEXTHOP_INTERFACE
                } else {
                    FWPM_CONDITION_IP_LOCAL_INTERFACE
                };
                (
                    field,
                    FWP_MATCH_NOT_EQUAL,
                    FWP_UINT64,
                    Value {
                        uint64: &mut self.luid,
                    },
                )
            }
            WrongSource(ip) => (
                FWPM_CONDITION_IP_LOCAL_ADDRESS,
                FWP_MATCH_NOT_EQUAL,
                FWP_UINT32,
                Value { uint32: ip.into() },
            ),
            Destination(net) => {
                self.network = FWP_V4_ADDR_AND_MASK {
                    addr: net.network().into(),
                    mask: net.netmask().into(),
                };
                (
                    FWPM_CONDITION_IP_REMOTE_ADDRESS,
                    FWP_MATCH_EQUAL,
                    FWP_V4_ADDR_MASK,
                    Value {
                        v4AddrMask: &mut self.network,
                    },
                )
            }
            Peer(ip) | NotPeer(ip) => (
                FWPM_CONDITION_IP_REMOTE_ADDRESS,
                if matches!(test, Peer(_)) {
                    FWP_MATCH_EQUAL
                } else {
                    FWP_MATCH_NOT_EQUAL
                },
                FWP_UINT32,
                Value { uint32: ip.into() },
            ),
            NotUdp => (
                FWPM_CONDITION_IP_PROTOCOL,
                FWP_MATCH_NOT_EQUAL,
                FWP_UINT8,
                Value { uint8: 17 },
            ),
            Below(port) | Above(port) => (
                FWPM_CONDITION_IP_REMOTE_PORT,
                if matches!(test, Below(_)) {
                    FWP_MATCH_LESS
                } else {
                    FWP_MATCH_GREATER
                },
                FWP_UINT16,
                Value { uint16: port },
            ),
        };
        FWPM_FILTER_CONDITION0 {
            fieldKey: field,
            matchType: op,
            conditionValue: FWP_CONDITION_VALUE0 {
                r#type: kind,
                Anonymous: data,
            },
        }
    }
}

// SAFETY: Caller must supply a BFE result with the nested pointers alive
// for the duration of the call, or an equivalent local Storage encoding.
pub(super) unsafe fn matches(test: Test, actual: &FWPM_FILTER_CONDITION0) -> bool {
    let mut storage = Storage::default();
    let expected = storage.encode(test);
    if !same(&expected.fieldKey, &actual.fieldKey) || actual.matchType != expected.matchType {
        return false;
    }
    let a = &actual.conditionValue;
    let b = &expected.conditionValue;
    // SAFETY: Read only the fields selected by their corresponding value
    // tags. All BFE pointers are borrowed from the caller's live result.
    // The expected value uses storage on this stack frame.
    unsafe {
        match (a.r#type, b.r#type) {
            (FWP_UINT8, FWP_UINT8) => a.Anonymous.uint8 == b.Anonymous.uint8,
            (FWP_UINT16, FWP_UINT16) => a.Anonymous.uint16 == b.Anonymous.uint16,
            (FWP_UINT32, FWP_UINT32) => a.Anonymous.uint32 == b.Anonymous.uint32,
            (FWP_UINT64, FWP_UINT64) => a.Anonymous.uint64.as_ref() == Some(&storage.luid),
            (FWP_V4_ADDR_MASK, FWP_V4_ADDR_MASK) => {
                a.Anonymous.v4AddrMask.as_ref().is_some_and(|m| {
                    m.addr == storage.network.addr && m.mask == storage.network.mask
                })
            }
            // A single IPv4 host and an all-ones mask describe the same set.
            (FWP_UINT32, FWP_V4_ADDR_MASK) => {
                storage.network.mask == u32::MAX && a.Anonymous.uint32 == storage.network.addr
            }
            (FWP_V4_ADDR_MASK, FWP_UINT32) => a
                .Anonymous
                .v4AddrMask
                .as_ref()
                .is_some_and(|m| m.mask == u32::MAX && m.addr == b.Anonymous.uint32),
            _ => false,
        }
    }
}

#[test]
fn policy_conditions_round_trip_in_bfe_format_with_distinct_fields() {
    use crate::{Ipv4Addr, Policy, Uuid};
    let nets = [
        "192.0.2.0/24".parse().unwrap(),
        "198.51.100.7/32".parse().unwrap(),
    ];
    let peer = Ipv4Addr::new(203, 0, 113, 88);
    for (routes, ports) in [
        (&nets[..], (51820, 51821)),
        (&[][..], (51820, 51821)),
        (&[][..], (40000, 40001)),
    ] {
        let policy = Policy::new(Uuid::new_v4(), 0xaabb_ccdd_eeff, peer, ports, routes).unwrap();
        for rule in policy.rules() {
            let mut fields = Vec::new();
            for test in rule.conditions {
                let mut storage = Storage::default();
                let mut value = storage.encode(test);
                assert!(!fields.iter().any(|key| same(key, &value.fieldKey)));
                fields.push(value.fieldKey);
                // SAFETY: The local encoded value borrows the live storage.
                assert!(unsafe { matches(test, &value) });
                value.matchType = FWP_MATCH_PREFIX;
                // SAFETY: The discriminant and backing allocation are unchanged.
                assert!(!unsafe { matches(test, &value) });
                if let Test::Destination(net) = test {
                    assert_eq!(storage.network.addr.to_be_bytes(), net.addr().octets());
                    assert_eq!(storage.network.mask.to_be_bytes(), net.netmask().octets());
                }
            }
        }
    }
}
