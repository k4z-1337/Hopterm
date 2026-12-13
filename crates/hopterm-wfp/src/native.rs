//! Windows Filtering Platform ABI. Pointers passed to BFE are borrowed for
//! synchronous calls. BFE-owned results never cross this module's boundary.

use super::{
    Policy, Uuid,
    policy::{CHANGED, Layer, MAX_RECORD, Rule, Test},
};
use sha2::{Digest, Sha256};
use std::{
    ptr::{null, null_mut},
    slice,
};
use windows_sys::{
    Win32::{
        Foundation::{FWP_E_FILTER_NOT_FOUND, FWP_E_SUBLAYER_NOT_FOUND, HANDLE},
        NetworkManagement::WindowsFilteringPlatform::*,
        System::Rpc::RPC_C_AUTHN_WINNT,
    },
    core::GUID,
};

mod conditions;

type Result<T> = std::result::Result<T, String>;

fn check(code: u32, operation: &str) -> Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(format!(
            "Windows VPN firewall {operation} failed ({code:#010x})"
        ))
    }
}

fn same(a: &GUID, b: &GUID) -> bool {
    (a.data1, a.data2, a.data3, a.data4) == (b.data1, b.data2, b.data3, b.data4)
}

// A dedicated GUID namespace, unique per random session. Slot zero belongs
// to the sublayer. Disconnect never deletes entries by name or wildcard.
fn key(session: Uuid, slot: usize) -> GUID {
    let digest = Sha256::new()
        .chain_update(b"HopTerm Windows VPN guard v1\0")
        .chain_update(session.as_bytes())
        .chain_update((slot as u32).to_be_bytes())
        .finalize();
    let mut id = [0; 16];
    id.copy_from_slice(&digest[..16]);
    GUID::from_u128(u128::from_be_bytes(id))
}

fn layer(layer: Layer) -> GUID {
    match layer {
        Layer::Connect4 => FWPM_LAYER_ALE_AUTH_CONNECT_V4,
        Layer::Transport4 => FWPM_LAYER_OUTBOUND_TRANSPORT_V4,
        Layer::Packet4 => FWPM_LAYER_OUTBOUND_IPPACKET_V4,
        Layer::Transport6 => FWPM_LAYER_OUTBOUND_TRANSPORT_V6,
        Layer::Packet6 => FWPM_LAYER_OUTBOUND_IPPACKET_V6,
    }
}

fn label() -> Vec<u16> {
    "HopTerm VPN kill switch\0".encode_utf16().collect()
}

fn expected_filter_flags(flags: FWPM_FILTER_FLAGS) -> bool {
    // Windows Server 2025 can choose to index a filter at insertion even
    // when its input flags were zero. This is a lookup optimization only.
    // Reject all other changes, including disabled and persistent filters.
    flags & !FWPM_FILTER_FLAG_INDEXED == 0
}

#[test]
fn accept_automatic_indexing_but_no_policy_changes() {
    assert!(expected_filter_flags(0));
    assert!(expected_filter_flags(FWPM_FILTER_FLAG_INDEXED));
    assert!(!expected_filter_flags(FWPM_FILTER_FLAG_PERSISTENT));
    assert!(!expected_filter_flags(
        FWPM_FILTER_FLAG_INDEXED | FWPM_FILTER_FLAG_DISABLED
    ));
    assert!(!expected_filter_flags(FWPM_FILTER_FLAG_CLEAR_ACTION_RIGHT));
    assert!(!expected_filter_flags(1 << 31));
}

pub(super) struct Transaction {
    handle: HANDLE,
    active: bool,
}

impl Drop for Transaction {
    fn drop(&mut self) {
        // SAFETY: We own this open BFE handle. On any failure or panic,
        // roll back our outstanding transaction before closing the session.
        unsafe {
            if self.active {
                FwpmTransactionAbort0(self.handle);
            }
            FwpmEngineClose0(self.handle);
        }
    }
}

fn transaction<T>(flags: u32, f: impl FnOnce(&Transaction) -> Result<T>) -> Result<T> {
    let mut handle = null_mut();
    // SAFETY: Local engine, default caller credentials, and a writable handle
    // slot. A null session selects a non-dynamic session, deliberately.
    let status = unsafe { FwpmEngineOpen0(null(), RPC_C_AUTHN_WINNT, null(), null(), &mut handle) };
    check(status, "open")?;
    let mut tx = Transaction {
        handle,
        active: false,
    };
    // SAFETY: Open handle with no outstanding transaction.
    check(unsafe { FwpmTransactionBegin0(handle, flags) }, "begin")?;
    tx.active = true;
    let value = f(&tx)?;
    // SAFETY: Exactly one active transaction owned by tx.
    check(unsafe { FwpmTransactionCommit0(handle) }, "commit")?;
    tx.active = false;
    Ok(value)
}

pub(super) fn update<T>(f: impl FnOnce(&Transaction) -> Result<T>) -> Result<T> {
    transaction(0, f)
}

pub(super) fn read<T>(f: impl FnOnce(&Transaction) -> Result<T>) -> Result<T> {
    transaction(FWPM_TXN_READ_ONLY, f)
}

// Holds precisely one successful Fwpm*GetByKey0 result including its nested
// allocations. Never wrap stack buffers or caller-owned data in this type.
struct Returned<T>(*mut T);
impl<T> Drop for Returned<T> {
    fn drop(&mut self) {
        let mut allocation = self.0.cast();
        // SAFETY: allocation came from BFE. It has no other owner.
        unsafe { FwpmFreeMemory0(&mut allocation) };
    }
}

impl Transaction {
    pub(super) fn install(&self, policy: &Policy) -> Result<()> {
        let mut name = label();
        let mut bytes = policy.record();
        let sublayer = FWPM_SUBLAYER0 {
            subLayerKey: key(policy.session, 0),
            displayData: FWPM_DISPLAY_DATA0 {
                name: name.as_mut_ptr(),
                description: null_mut(),
            },
            providerData: FWP_BYTE_BLOB {
                size: bytes.len() as u32,
                data: bytes.as_mut_ptr(),
            },
            // Highest priority, only hard blocks. Nothing is persistent.
            weight: u16::MAX,
            ..Default::default()
        };
        // SAFETY: All label and record storage lives through this synchronous
        // call. A null security descriptor selects BFE's default descriptor.
        let status = unsafe { FwpmSubLayerAdd0(self.handle, &sublayer, null_mut()) };
        check(status, "create session")?;
        for (i, rule) in policy.rules().iter().enumerate() {
            let mut backing = vec![conditions::Storage::default(); rule.conditions.len()];
            let mut values = rule
                .conditions
                .iter()
                .zip(&mut backing)
                .map(|(&test, storage)| storage.encode(test))
                .collect::<Vec<_>>();
            let filter = FWPM_FILTER0 {
                filterKey: key(policy.session, i + 1),
                displayData: sublayer.displayData,
                subLayerKey: sublayer.subLayerKey,
                layerKey: layer(rule.layer),
                numFilterConditions: values.len() as u32,
                filterCondition: values.as_mut_ptr(),
                action: FWPM_ACTION0 {
                    r#type: FWP_ACTION_BLOCK,
                    ..Default::default()
                },
                ..Default::default()
            };
            // SAFETY: name, values and all backing objects stay in scope and
            // stable during the synchronous call. No out-ID is requested.
            let status = unsafe { FwpmFilterAdd0(self.handle, &filter, null_mut(), null_mut()) };
            check(status, &format!("add {:?} filter {}", rule.layer, i + 1))?;
        }
        // Some BFE versions normalize submitted records. Exercise the same
        // readback path used during recovery *before* commit. An unsupported
        // representation must roll back, never strand a live block rule.
        if !self.installed(policy)? {
            return Err("Could not verify all Windows VPN rules before activation".into());
        }
        Ok(())
    }

    fn saved(&self, session: Uuid) -> Result<Option<Policy>> {
        let mut ptr = null_mut();
        // SAFETY: Open engine and valid output slot for a BFE allocation.
        let status = unsafe { FwpmSubLayerGetByKey0(self.handle, &key(session, 0), &mut ptr) };
        if status == FWP_E_SUBLAYER_NOT_FOUND as u32 {
            return Ok(None);
        }
        check(status, "read session")?;
        let memory = Returned(ptr);
        // SAFETY: The successful lookup returns a BFE-owned structure. The
        // guard frees it only after parsing the embedded record.
        let item = unsafe { memory.0.as_ref() }.ok_or("Windows returned an empty VPN sublayer")?;
        let data = &item.providerData;
        if item.flags != 0
            || !item.providerKey.is_null()
            || item.weight != u16::MAX
            || data.size as usize > MAX_RECORD
            || data.data.is_null()
        {
            return Err(format!(
                "{CHANGED} Sublayer flags={:#x}, provider={}, weight={}, record bytes={}.",
                item.flags,
                !item.providerKey.is_null(),
                item.weight,
                data.size
            ));
        }
        // SAFETY: BFE supplies data.size bytes, bounded above, held by memory.
        let bytes = unsafe { slice::from_raw_parts(data.data, data.size as usize) };
        Policy::parse(session, bytes)
            .map(Some)
            .map_err(|e| format!("{e} Invalid session record ({} bytes).", bytes.len()))
    }

    fn matches(&self, session: Uuid, slot: usize, rule: &Rule) -> Result<bool> {
        let mut ptr = null_mut();
        // SAFETY: Open engine, initialized key and valid output pointer.
        let status = unsafe { FwpmFilterGetByKey0(self.handle, &key(session, slot), &mut ptr) };
        if status == FWP_E_FILTER_NOT_FOUND as u32 {
            return Ok(false);
        }
        check(status, "read filter")?;
        let memory = Returned(ptr);
        // SAFETY: Open transaction, successful lookup and live result guard.
        let item = unsafe { memory.0.as_ref() }.ok_or("Windows returned an empty VPN filter")?;
        if !same(&item.subLayerKey, &key(session, 0))
            || !same(&item.layerKey, &layer(rule.layer))
            || item.action.r#type != FWP_ACTION_BLOCK
            || !expected_filter_flags(item.flags)
            || !item.providerKey.is_null()
            || item.numFilterConditions as usize != rule.conditions.len()
            || item.filterCondition.is_null()
        {
            return Err(format!(
                "{CHANGED} Filter {slot} {:?}, sublayer={}, layer={}, action={:#x}, flags={:#x}, provider={}, conditions={}.",
                rule.layer,
                same(&item.subLayerKey, &key(session, 0)),
                same(&item.layerKey, &layer(rule.layer)),
                item.action.r#type,
                item.flags,
                !item.providerKey.is_null(),
                item.numFilterConditions
            ));
        }
        // SAFETY: BFE owns a contiguous array of exactly the reported length.
        // Length is independently checked against our bounded policy.
        let values = unsafe { slice::from_raw_parts(item.filterCondition, rule.conditions.len()) };
        // WFP can reorder the conditions. Our rules use each field only once.
        for (n, &test) in rule.conditions.iter().enumerate() {
            if !values.iter().any(|v| {
                // SAFETY: All values and nested payloads remain live under
                // the result guard for this entire comparison.
                unsafe { conditions::matches(test, v) }
            }) {
                // Report only WFP schema identifiers, never actual addresses,
                // ports, device identifiers, session IDs or recovery bytes.
                let mut storage = conditions::Storage::default();
                let expected = storage.encode(test);
                let describe = |v: &FWPM_FILTER_CONDITION0| {
                    format!(
                        "{:08x}/{}/{}",
                        v.fieldKey.data1, v.matchType, v.conditionValue.r#type
                    )
                };
                return Err(format!(
                    "{CHANGED} Filter {slot} {:?}, condition {n} expected {}, found {}.",
                    rule.layer,
                    describe(&expected),
                    values.iter().map(describe).collect::<Vec<_>>().join(", ")
                ));
            }
        }
        Ok(true)
    }

    pub(super) fn installed(&self, policy: &Policy) -> Result<bool> {
        if self.saved(policy.session)?.as_ref() != Some(policy) {
            return Ok(false);
        }
        for (i, rule) in policy.rules().iter().enumerate() {
            if !self.matches(policy.session, i + 1, rule)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(super) fn remove(&self, session: Uuid) -> Result<()> {
        let Some(policy) = self.saved(session)? else {
            return Ok(());
        };
        for (i, rule) in policy.rules().iter().enumerate() {
            if self.matches(session, i + 1, rule)? {
                // SAFETY: Verified the exact key and contents under the same
                // write transaction. A foreign or altered filter aborts it.
                let status = unsafe { FwpmFilterDeleteByKey0(self.handle, &key(session, i + 1)) };
                check(status, "remove filter")?;
            }
        }
        // SAFETY: Only the session layer whose ownership we verified. WFP
        // rejects removal if an unexpected object still references it.
        let status = unsafe { FwpmSubLayerDeleteByKey0(self.handle, &key(session, 0)) };
        check(status, "remove session")
    }
}
