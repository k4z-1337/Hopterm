//! The only WireGuard FFI boundary. No caller-supplied DLLs or callbacks.
use super::{Config, HEADER, Result, SIZE};
use libloading::os::windows::Library;
use sha2::{Digest, Sha256};
use std::{
    ffi::c_void,
    fs::File,
    io::Read,
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    process::Child,
    ptr::{self, NonNull},
};
use windows_sys::Win32::System::{
    JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    },
    LibraryLoader::LOAD_LIBRARY_SEARCH_SYSTEM32,
};

const FILE: &str = r"C:\Program Files\HopTerm VPN\wireguard.dll";
const DIGEST: &str = "b1b85e072c45d81358be29d94c599dc76652f912be8c0f0a41e2d5d89a6461d3";
const LOAD: &str = "Check the signed WireGuardNT 1.1 x64 driver in the VPN installation";
type Handle = *mut c_void;
type Create = unsafe extern "system" fn(*const u16, *const u16, *const c_void) -> Handle;
type Close = unsafe extern "system" fn(Handle);
type Luid = unsafe extern "system" fn(Handle, *mut u64);
type SetState = unsafe extern "system" fn(Handle, u32) -> i32;
type SetConfig = unsafe extern "system" fn(Handle, *const u8, u32) -> i32;
type GetConfig = unsafe extern "system" fn(Handle, *mut u8, *mut u32) -> i32;

fn library() -> Result<Library> {
    // Reject reparse points. Hold an open read-only sharing handle through
    // LoadLibraryEx, and restrict dependency resolution to System32.
    let mut dll = File::options()
        .read(true)
        .share_mode(1)
        .custom_flags(0x0020_0000)
        .open(FILE)
        .map_err(|_| LOAD)?;
    let meta = dll.metadata().map_err(|_| LOAD)?;
    if !meta.is_file() || meta.len() > 16 * 1024 * 1024 {
        return Err(LOAD.into());
    }
    let mut bytes = Vec::new();
    dll.read_to_end(&mut bytes).map_err(|_| LOAD)?;
    if hex::encode(Sha256::digest(&bytes)) != DIGEST {
        return Err(LOAD.into());
    }
    // SAFETY: Only the hash-pinned upstream binary at the fixed admin-only
    // path can be loaded. Its published 1.1 ABI defines all functions below.
    unsafe { Library::load_with_flags(FILE, LOAD_LIBRARY_SEARCH_SYSTEM32) }.map_err(|_| LOAD.into())
}

pub(super) struct Device {
    adapter: NonNull<c_void>,
    close: Close,
    state: SetState,
    get: GetConfig,
    set: SetConfig,
    id: u64,
    _dll: Library,
}

impl Device {
    pub(super) fn create(name: &str) -> Result<Self> {
        let id = name
            .strip_prefix("HopTerm-")
            .ok_or("Invalid adapter name")?;
        if id.len() != 12 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("Invalid adapter id".into());
        }
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<_>>();
        let name = wide(name);
        let kind = wide("HopTerm");
        let dll = library()?;
        // SAFETY: Symbol types and calling convention match the pinned API.
        // Each function pointer is kept alive by the library in Device.
        let (create, close, luid, state, get, set) = unsafe {
            (
                *dll.get::<Create>(b"WireGuardCreateAdapter\0")
                    .map_err(|_| LOAD)?,
                *dll.get::<Close>(b"WireGuardCloseAdapter\0")
                    .map_err(|_| LOAD)?,
                *dll.get::<Luid>(b"WireGuardGetAdapterLUID\0")
                    .map_err(|_| LOAD)?,
                *dll.get::<SetState>(b"WireGuardSetAdapterState\0")
                    .map_err(|_| LOAD)?,
                *dll.get::<GetConfig>(b"WireGuardGetConfiguration\0")
                    .map_err(|_| LOAD)?,
                *dll.get::<SetConfig>(b"WireGuardSetConfiguration\0")
                    .map_err(|_| LOAD)?,
            )
        };
        // SAFETY: Both strings are NUL terminated. Passing NULL requests a new GUID.
        let raw = unsafe { create(name.as_ptr(), kind.as_ptr(), ptr::null()) };
        let adapter = NonNull::new(raw).ok_or("Could not create a WireGuardNT adapter")?;
        let mut id = 0u64;
        // SAFETY: A NET_LUID is an aligned, writable 64-bit integer.
        unsafe { luid(raw, &mut id) };
        let device = Self {
            adapter,
            close,
            state,
            get,
            set,
            id,
            _dll: dll,
        };
        if id == 0 {
            return Err("Missing WireGuard adapter identifier".into());
        }
        Ok(device)
    }
    pub(super) fn luid(&self) -> u64 {
        self.id
    }
    pub(super) fn set(&self, c: &Config, len: usize) -> Result<()> {
        assert!((HEADER..=SIZE).contains(&len));
        // SAFETY: The initialized, eight-byte-aligned config outlives this synchronous call.
        if unsafe { (self.set)(self.adapter.as_ptr(), c.0.as_ptr(), len as u32) } == 0 {
            return Err("Cannot configure the WireGuard peer".into());
        }
        Ok(())
    }
    pub(super) fn read(&self, c: &mut Config) -> Result<()> {
        let mut bytes = SIZE as u32;
        // SAFETY: The buffer is aligned and writable over the entire supplied capacity.
        if unsafe { (self.get)(self.adapter.as_ptr(), c.0.as_mut_ptr(), &mut bytes) } == 0
            || !(HEADER..=SIZE).contains(&(bytes as usize))
        {
            return Err("Cannot read the WireGuard peer".into());
        }
        Ok(())
    }
    pub(super) fn state(&self, up: u32) -> Result<()> {
        // SAFETY: Device owns the live adapter and only passes DOWN or UP.
        if unsafe { (self.state)(self.adapter.as_ptr(), up) } == 0 {
            return Err("Cannot switch WireGuard adapter state".into());
        }
        Ok(())
    }
}
impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: Sole owning handle, closed before unloading the function table.
        unsafe { (self.close)(self.adapter.as_ptr()) }
    }
}

/// Loss of the privileged supervisor must also end its key exchange process.
pub struct ChildJob(OwnedHandle);
impl ChildJob {
    pub fn new() -> Result<Self> {
        let bad = "Cannot create the VPN process group";
        // SAFETY: NULL name and attributes request an unnamed, non-inherited job.
        let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if job.is_null() {
            return Err(bad.into());
        }
        // SAFETY: The successful CreateJobObjectW returned an owned kernel handle.
        let handle = unsafe { OwnedHandle::from_raw_handle(job) };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: Class, length and pointer refer to the initialized limits above.
        if unsafe {
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                ptr::from_ref(&limits).cast(),
                size_of_val(&limits) as u32,
            )
        } == 0
        {
            return Err(bad.into());
        }
        Ok(Self(handle))
    }
    pub fn supervise(&self, child: &Child) -> Result<()> {
        // SAFETY: Both borrowed handles are live and point to the required handle types.
        if unsafe { AssignProcessToJobObject(self.0.as_raw_handle(), child.as_raw_handle()) } == 0 {
            return Err("Cannot supervise Rosenpass".into());
        }
        Ok(())
    }
}

// Current-account DPAPI only. Keep both the Rust and Win32 plaintext
// allocations short lived. A different administrator must not silently
// rotate the machine's identity when unsealing fails.
fn protect(input: &[u8], encrypt: bool) -> Result<zeroize::Zeroizing<Vec<u8>>> {
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    };
    use zeroize::{Zeroize, Zeroizing};
    let err = "Cannot access the VPN keys under this Windows account";
    if input.is_empty() || input.len() > 65536 {
        return Err(err.into());
    }
    let data = CRYPT_INTEGER_BLOB {
        cbData: input.len() as u32,
        pbData: input.as_ptr().cast_mut(),
    };
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: DPAPI treats the input blob as read-only. Optional parameters
    // are null, out points to a fresh writable blob, and UI is forbidden.
    let ok = unsafe {
        if encrypt {
            CryptProtectData(
                &data,
                ptr::null(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &data,
                ptr::null_mut(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        }
    };
    if ok == 0 || out.pbData.is_null() {
        return Err(err.into());
    }
    // SAFETY: Successful DPAPI call gives us cbData bytes owned until LocalFree.
    let bytes = unsafe { std::slice::from_raw_parts_mut(out.pbData, out.cbData as usize) };
    let owned = Zeroizing::new(bytes.to_vec());
    bytes.zeroize();
    // SAFETY: Single release of the allocation returned by DPAPI above.
    unsafe { LocalFree(out.pbData.cast()) };
    Ok(owned)
}

pub fn seal(secret: &[u8]) -> Result<zeroize::Zeroizing<Vec<u8>>> {
    protect(secret, true)
}
pub fn unseal(blob: &[u8]) -> Result<zeroize::Zeroizing<Vec<u8>>> {
    protect(blob, false)
}

#[test]
fn protected_identity_is_bound_and_checked() {
    let key = [6u8; 13568];
    let mut blob = seal(&key).unwrap();
    assert!(!blob.windows(32).any(|v| v == [6; 32]));
    assert_eq!(unseal(&blob).unwrap().as_slice(), key);
    let i = blob.len() / 2;
    blob[i] ^= 1;
    assert!(unseal(&blob).is_err());
}
