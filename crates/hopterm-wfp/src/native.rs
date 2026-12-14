//! Windows Filtering Platform ABI. Pointers passed to BFE are borrowed for
//! synchronous calls. BFE-owned results never cross this module's boundary.

use super::{
    Policy, Uuid,
    policy::{CHANGED, Layer, MAX_RECORD, Rule, TOP, Test},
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

/// The weight in effect must be the one recorded at installation, whether
/// that is the top weight or a lower one that Windows assigned.
fn same_weight(stored: u16, recorded: u16) -> Result<()> {
    if stored != recorded {
        return Err(format!(
            "{CHANGED} Sublayer weight={stored}, recorded weight={recorded}."
        ));
    }
    Ok(())
}

#[test]
fn an_assigned_weight_is_kept_and_any_later_change_is_tampering() {
    assert!(same_weight(TOP, TOP).is_ok());
    assert!(same_weight(65532, 65532).is_ok());
    assert!(same_weight(65532, TOP).unwrap_err().starts_with(CHANGED));
    assert!(same_weight(TOP, 65532).is_err());
    assert!(same_weight(65531, 65532).is_err());
}

/// Whether a filter in a higher sublayer could release traffic that a plain
/// block filter in a lower sublayer denies. See `Transaction::unshadowed`.
fn can_overrule(action: FWP_ACTION_TYPE, flags: FWPM_FILTER_FLAGS) -> bool {
    match action {
        FWP_ACTION_PERMIT => flags & FWPM_FILTER_FLAG_CLEAR_ACTION_RIGHT != 0,
        FWP_ACTION_CALLOUT_TERMINATING | FWP_ACTION_CALLOUT_UNKNOWN => true,
        _ => false,
    }
}

#[test]
fn only_hard_permits_and_deciding_callouts_can_overrule_lower_blocks() {
    assert!(can_overrule(
        FWP_ACTION_PERMIT,
        FWPM_FILTER_FLAG_CLEAR_ACTION_RIGHT
    ));
    assert!(can_overrule(
        FWP_ACTION_PERMIT,
        FWPM_FILTER_FLAG_CLEAR_ACTION_RIGHT | FWPM_FILTER_FLAG_INDEXED
    ));
    assert!(can_overrule(FWP_ACTION_CALLOUT_TERMINATING, 0));
    assert!(can_overrule(FWP_ACTION_CALLOUT_UNKNOWN, 0));
    assert!(!can_overrule(FWP_ACTION_PERMIT, 0));
    assert!(!can_overrule(
        FWP_ACTION_PERMIT,
        FWPM_FILTER_FLAG_PERSISTENT
    ));
    assert!(!can_overrule(
        FWP_ACTION_BLOCK,
        FWPM_FILTER_FLAG_CLEAR_ACTION_RIGHT
    ));
    assert!(!can_overrule(FWP_ACTION_CALLOUT_INSPECTION, 0));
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
    fn add_sublayer(&self, policy: &Policy, weight: u16) -> Result<u16> {
        let mut name = label();
        let mut bytes = policy.record(weight);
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
            // Only hard blocks. Nothing is persistent.
            weight,
            ..Default::default()
        };
        // SAFETY: All label and record storage lives through this synchronous
        // call. A null security descriptor selects BFE's default descriptor.
        let status = unsafe { FwpmSubLayerAdd0(self.handle, &sublayer, null_mut()) };
        check(status, "create session")?;
        self.weight(policy.session)
    }

    /// The weight BFE actually stored for this session's sublayer.
    fn weight(&self, session: Uuid) -> Result<u16> {
        let mut ptr = null_mut();
        // SAFETY: Open engine and valid output slot for a BFE allocation.
        let status = unsafe { FwpmSubLayerGetByKey0(self.handle, &key(session, 0), &mut ptr) };
        check(status, "read session")?;
        let memory = Returned(ptr);
        // SAFETY: Successful lookup. The guard frees it after this read.
        let item = unsafe { memory.0.as_ref() }.ok_or("Windows returned an empty VPN sublayer")?;
        Ok(item.weight)
    }

    pub(super) fn install(&self, policy: &Policy) -> Result<()> {
        // Ask for the highest priority. Windows can store a lower weight when
        // other products already hold the top weights (seen: 65532 beside
        // another VPN). The record must name the weight that is really in
        // effect, so re-create the still-empty sublayer once, inside this
        // uncommitted transaction, with that weight and a record naming it.
        let assigned = self.add_sublayer(policy, TOP)?;
        if assigned != TOP {
            // SAFETY: Our own sublayer, created above in this transaction.
            let status = unsafe { FwpmSubLayerDeleteByKey0(self.handle, &key(policy.session, 0)) };
            check(status, "replace session")?;
            if self.add_sublayer(policy, assigned)? != assigned {
                return Err(
                    "Windows changed the VPN firewall priority during setup. No rules were added."
                        .into(),
                );
            }
        }
        for (i, rule) in policy.rules().iter().enumerate() {
            let mut backing = vec![conditions::Storage::default(); rule.conditions.len()];
            let mut values = rule
                .conditions
                .iter()
                .zip(&mut backing)
                .map(|(&test, storage)| storage.encode(test))
                .collect::<Vec<_>>();
            let mut name = label();
            let filter = FWPM_FILTER0 {
                filterKey: key(policy.session, i + 1),
                displayData: FWPM_DISPLAY_DATA0 {
                    name: name.as_mut_ptr(),
                    description: null_mut(),
                },
                subLayerKey: key(policy.session, 0),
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

    /// The recorded policy and the weight it names. The stored weight must
    /// equal the recorded one: a change after installation is tampering.
    fn saved(&self, session: Uuid) -> Result<Option<(Policy, u16)>> {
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
        let (policy, weight) = Policy::parse(session, bytes)
            .map_err(|e| format!("{e} Invalid session record ({} bytes).", bytes.len()))?;
        same_weight(item.weight, weight)?;
        Ok(Some((policy, weight)))
    }

    /// Fail when another product could overrule this session's blocks.
    ///
    /// WFP evaluates sublayers from the highest weight down. A block in any
    /// sublayer overrides permits, except a "hard" permit: a permit whose
    /// filter clears the action right (FWPM_FILTER_FLAG_CLEAR_ACTION_RIGHT)
    /// in a higher sublayer cannot be overridden by a plain block filter
    /// below it. Callouts can decide permit and clear that right at run time,
    /// so a terminating or unknown callout above us counts as well. Plain
    /// permits, blocks and inspection callouts above us cannot release our
    /// blocks. Sublayers of equal weight have no defined order, so they count
    /// as above. https://learn.microsoft.com/windows/win32/fwp/filter-arbitration
    fn unshadowed(&self, policy: &Policy, weight: u16) -> Result<()> {
        let own = key(policy.session, 0);
        let above = self
            .sublayers()?
            .into_iter()
            .filter(|(id, w)| *w >= weight && !same(id, &own))
            .map(|(id, _)| id)
            .collect::<Vec<_>>();
        if above.is_empty() {
            return Ok(());
        }
        let mut found = 0;
        for layer_id in policy.layers() {
            self.filters(layer(layer_id), |filter| {
                if above.iter().any(|id| same(id, &filter.subLayerKey))
                    && can_overrule(filter.action.r#type, filter.flags)
                {
                    found += 1;
                }
            })?;
        }
        if found != 0 {
            return Err(format!(
                "Another VPN or firewall has {found} rule(s) with a higher priority than the HopTerm kill switch that could let traffic bypass it. Disconnect or quit the other product, then retry."
            ));
        }
        Ok(())
    }

    fn sublayers(&self) -> Result<Vec<(GUID, u16)>> {
        let mut handle = null_mut();
        // SAFETY: Open engine, null template (all sublayers), writable slot.
        let status = unsafe { FwpmSubLayerCreateEnumHandle0(self.handle, null(), &mut handle) };
        check(status, "list sublayers")?;
        let mut list = Vec::new();
        let result = loop {
            let mut entries = null_mut();
            let mut count = 0u32;
            // SAFETY: Valid enumeration handle and output slots.
            let status =
                unsafe { FwpmSubLayerEnum0(self.handle, handle, 256, &mut entries, &mut count) };
            if let Err(e) = check(status, "list sublayers") {
                break Err(e);
            }
            if entries.is_null() || count == 0 {
                break Ok(());
            }
            let memory = Returned(entries);
            // SAFETY: BFE returned `count` valid pointers held by memory.
            for &item in unsafe { slice::from_raw_parts(memory.0, count as usize) } {
                // SAFETY: Each entry stays valid while memory is alive.
                if let Some(item) = unsafe { item.as_ref() } {
                    list.push((item.subLayerKey, item.weight));
                }
            }
            if count < 256 {
                break Ok(());
            }
        };
        // SAFETY: Handle created above and destroyed exactly once.
        unsafe { FwpmSubLayerDestroyEnumHandle0(self.handle, handle) };
        result.map(|()| list)
    }

    fn filters(&self, layer_key: GUID, mut visit: impl FnMut(&FWPM_FILTER0)) -> Result<()> {
        let template = FWPM_FILTER_ENUM_TEMPLATE0 {
            layerKey: layer_key,
            enumType: FWP_FILTER_ENUM_OVERLAPPING,
            actionMask: u32::MAX,
            ..Default::default()
        };
        let mut handle = null_mut();
        // SAFETY: Open engine and a template that lives through the call.
        let status = unsafe { FwpmFilterCreateEnumHandle0(self.handle, &template, &mut handle) };
        check(status, "list filters")?;
        let result = loop {
            let mut entries = null_mut();
            let mut count = 0u32;
            // SAFETY: Valid enumeration handle and output slots.
            let status =
                unsafe { FwpmFilterEnum0(self.handle, handle, 1024, &mut entries, &mut count) };
            if let Err(e) = check(status, "list filters") {
                break Err(e);
            }
            if entries.is_null() || count == 0 {
                break Ok(());
            }
            let memory = Returned(entries);
            // SAFETY: BFE returned `count` valid pointers held by memory.
            for &item in unsafe { slice::from_raw_parts(memory.0, count as usize) } {
                // SAFETY: Each entry stays valid while memory is alive.
                if let Some(item) = unsafe { item.as_ref() } {
                    visit(item);
                }
            }
            if count < 1024 {
                break Ok(());
            }
        };
        // SAFETY: Handle created above and destroyed exactly once.
        unsafe { FwpmFilterDestroyEnumHandle0(self.handle, handle) };
        result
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
        let Some((saved, weight)) = self.saved(policy.session)? else {
            return Ok(false);
        };
        if saved != *policy {
            return Ok(false);
        }
        for (i, rule) in policy.rules().iter().enumerate() {
            if !self.matches(policy.session, i + 1, rule)? {
                return Ok(false);
            }
        }
        self.unshadowed(policy, weight)?;
        Ok(true)
    }

    pub(super) fn remove(&self, session: Uuid) -> Result<()> {
        // Disconnect never depends on other products' rules.
        let Some((policy, _)) = self.saved(session)? else {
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

/// A different product's sublayer at the top weight, for hosted tests. It
/// lives in a dynamic session, so BFE deletes it when the handle closes.
#[cfg(test)]
pub(super) struct Rival(HANDLE);

#[cfg(test)]
const RIVAL: GUID = GUID::from_u128(0x5b0e_7c1d_2f3a_4b6c_9d8e_7f60_5142_3a01);

#[cfg(test)]
impl Drop for Rival {
    fn drop(&mut self) {
        // SAFETY: We own this open dynamic BFE session.
        unsafe { FwpmEngineClose0(self.0) };
    }
}

#[cfg(test)]
impl Rival {
    pub(super) fn open() -> Result<Self> {
        let session = FWPM_SESSION0 {
            flags: FWPM_SESSION_FLAG_DYNAMIC,
            ..Default::default()
        };
        let mut handle = null_mut();
        // SAFETY: Local engine, a session description that lives through the
        // call and a writable handle slot.
        let status =
            unsafe { FwpmEngineOpen0(null(), RPC_C_AUTHN_WINNT, null(), &session, &mut handle) };
        check(status, "open rival")?;
        let rival = Self(handle);
        let mut name = "HopTerm test rival\0".encode_utf16().collect::<Vec<u16>>();
        let sublayer = FWPM_SUBLAYER0 {
            subLayerKey: RIVAL,
            displayData: FWPM_DISPLAY_DATA0 {
                name: name.as_mut_ptr(),
                description: null_mut(),
            },
            weight: TOP,
            ..Default::default()
        };
        // SAFETY: name lives through this synchronous call.
        let status = unsafe { FwpmSubLayerAdd0(rival.0, &sublayer, null_mut()) };
        check(status, "add rival")?;
        Ok(rival)
    }

    /// A hard permit for one documentation-only address at the connect layer.
    pub(super) fn hard_permit(&self, address: std::net::Ipv4Addr) -> Result<()> {
        let mut condition = FWPM_FILTER_CONDITION0 {
            fieldKey: FWPM_CONDITION_IP_REMOTE_ADDRESS,
            matchType: FWP_MATCH_EQUAL,
            conditionValue: FWP_CONDITION_VALUE0 {
                r#type: FWP_UINT32,
                Anonymous: FWP_CONDITION_VALUE0_0 {
                    uint32: address.into(),
                },
            },
        };
        let mut name = label();
        let filter = FWPM_FILTER0 {
            displayData: FWPM_DISPLAY_DATA0 {
                name: name.as_mut_ptr(),
                description: null_mut(),
            },
            flags: FWPM_FILTER_FLAG_CLEAR_ACTION_RIGHT,
            subLayerKey: RIVAL,
            layerKey: FWPM_LAYER_ALE_AUTH_CONNECT_V4,
            numFilterConditions: 1,
            filterCondition: &mut condition,
            action: FWPM_ACTION0 {
                r#type: FWP_ACTION_PERMIT,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: condition and name live through this synchronous call.
        let status = unsafe { FwpmFilterAdd0(self.0, &filter, null_mut(), null_mut()) };
        check(status, "add rival filter")
    }
}
