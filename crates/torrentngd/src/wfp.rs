//! Persistent deny filters scoped to this executable's kernel application ID.
//! A single transaction owns IPv4/6 and both ALE directions. No permit action
//! can override another application or the administrator's firewall policy.
use anyhow::{bail, ensure, Result};
use sha2::{Digest, Sha256};
use std::{
    os::windows::ffi::OsStrExt,
    ptr::{null, null_mut},
    slice,
};
use windows_sys::{
    core::GUID,
    Win32::{
        Foundation::{FWP_E_ALREADY_EXISTS, FWP_E_FILTER_NOT_FOUND, HANDLE},
        NetworkManagement::{
            IpHelper::ConvertInterfaceAliasToLuid, Ndis::NET_LUID_LH, WindowsFilteringPlatform::*,
        },
    },
};

fn ok(code: u32) -> Result<()> {
    ensure!(
        code == 0,
        "Windows filtering operation failed (0x{code:08x})"
    );
    Ok(())
}
fn same(a: GUID, b: GUID) -> bool {
    (a.data1, a.data2, a.data3, a.data4) == (b.data1, b.data2, b.data3, b.data4)
}

struct Engine(HANDLE);
impl Drop for Engine {
    fn drop(&mut self) {
        // Closing the handle aborts any incomplete transaction.
        unsafe {
            FwpmEngineClose0(self.0);
        }
    }
}
struct Owned<T>(*mut T);
impl<T> Drop for Owned<T> {
    fn drop(&mut self) {
        if !self.0.is_null() {
            let mut p = self.0.cast();
            unsafe {
                FwpmFreeMemory0(&mut p);
            }
        }
    }
}

fn key(id: &[u8], slot: u8) -> GUID {
    let mut h = Sha256::new();
    h.update(b"TorrentNG/WFP/v1");
    h.update([slot]);
    h.update(id);
    let bytes = h.finalize();
    GUID::from_u128(u128::from_be_bytes(bytes[..16].try_into().unwrap()))
}
fn condition(
    field: GUID,
    op: FWP_MATCH_TYPE,
    kind: FWP_DATA_TYPE,
    value: FWP_CONDITION_VALUE0_0,
) -> FWPM_FILTER_CONDITION0 {
    FWPM_FILTER_CONDITION0 {
        fieldKey: field,
        matchType: op,
        conditionValue: FWP_CONDITION_VALUE0 {
            r#type: kind,
            Anonymous: value,
        },
    }
}

// SAFETY: only called for live WFP-owned filters. Read union fields only
// after validating the discriminant, and keep the allocation until return.
unsafe fn matches_filter(
    actual: &FWPM_FILTER0,
    layer: GUID,
    sub: GUID,
    interface: GUID,
    luid: u64,
    app: &[u8],
) -> bool {
    if !same(actual.layerKey, layer)
        || !same(actual.subLayerKey, sub)
        || actual.action.r#type != FWP_ACTION_BLOCK
        || actual.flags & (FWPM_FILTER_FLAG_DISABLED | FWPM_FILTER_FLAG_PERSISTENT)
            != FWPM_FILTER_FLAG_PERSISTENT
        || actual.numFilterConditions != 3
        || actual.filterCondition.is_null()
    {
        return false;
    }
    let items = slice::from_raw_parts(actual.filterCondition, 3);
    let mut seen = 0;
    for item in items {
        let v = item.conditionValue;
        if same(item.fieldKey, FWPM_CONDITION_ALE_APP_ID)
            && item.matchType == FWP_MATCH_EQUAL
            && v.r#type == FWP_BYTE_BLOB_TYPE
        {
            if let Some(blob) = v.Anonymous.byteBlob.as_ref() {
                if !blob.data.is_null()
                    && blob.size as usize == app.len()
                    && slice::from_raw_parts(blob.data, app.len()) == app
                {
                    seen |= 1;
                }
            }
        } else if same(item.fieldKey, interface)
            && item.matchType == FWP_MATCH_NOT_EQUAL
            && v.r#type == FWP_UINT64
            && v.Anonymous.uint64.as_ref() == Some(&luid)
        {
            seen |= 2;
        } else if same(item.fieldKey, FWPM_CONDITION_FLAGS)
            && item.matchType == FWP_MATCH_FLAGS_NONE_SET
            && v.r#type == FWP_UINT32
            && v.Anonymous.uint32 == FWP_CONDITION_FLAG_IS_LOOPBACK
        {
            seen |= 4;
        }
    }
    seen == 7
}

pub(super) fn apply(op: &str, alias: &str) -> Result<()> {
    if !matches!(op, "install" | "verify" | "remove") || (op != "remove" && alias.is_empty()) {
        bail!("usage: torrentngd vpn install|verify ADAPTER or torrentngd vpn remove");
    }
    let mut luid = NET_LUID_LH::default();
    if op != "remove" {
        let alias: Vec<u16> = alias.encode_utf16().chain([0]).collect();
        // SAFETY: the terminated alias and output slot live through the call.
        unsafe {
            ok(ConvertInterfaceAliasToLuid(alias.as_ptr(), &mut luid))?;
            ensure!(
                luid.Value != 0 && (luid.Value >> 48) != 24,
                "select a non-loopback adapter"
            );
        }
    }
    // SAFETY: default zero for removal, otherwise initialized by IP Helper.
    let value = unsafe { luid.Value };
    transact(op, value)?;
    if op == "install" {
        transact("verify", value)?;
    }
    Ok(())
}

fn transact(op: &str, mut value: u64) -> Result<()> {
    let path = std::env::current_exe()?;
    let executable: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut name: Vec<u16> = "TorrentNG VPN boundary".encode_utf16().chain([0]).collect();
    // The strings, application identity, LUID and condition arrays stay
    // alive during all synchronous API calls. WFP copies on insertion.
    unsafe {
        let mut id = Owned(null_mut::<FWP_BYTE_BLOB>());
        ok(FwpmGetAppIdFromFileName0(executable.as_ptr(), &mut id.0))?;
        let blob =
            id.0.as_ref()
                .ok_or_else(|| anyhow::anyhow!("no application identity"))?;
        ensure!(
            blob.size > 0 && !blob.data.is_null(),
            "empty application identity"
        );
        let app = slice::from_raw_parts(blob.data, blob.size as usize);
        let mut handle = null_mut();
        ok(FwpmEngineOpen0(null(), 10, null(), null(), &mut handle))?;
        let engine = Engine(handle);
        let sub = key(app, 0);
        let display = FWPM_DISPLAY_DATA0 {
            name: name.as_mut_ptr(),
            description: null_mut(),
        };
        ok(FwpmTransactionBegin0(
            engine.0,
            if op == "verify" {
                FWPM_TXN_READ_ONLY
            } else {
                0
            },
        ))?;
        if op == "install" {
            let spec = FWPM_SUBLAYER0 {
                subLayerKey: sub,
                displayData: display,
                flags: FWPM_SUBLAYER_FLAG_PERSISTENT,
                weight: 0xf000,
                ..Default::default()
            };
            let rc = FwpmSubLayerAdd0(engine.0, &spec, null_mut());
            if rc != FWP_E_ALREADY_EXISTS as u32 {
                ok(rc)?;
            }
        }
        for (i, (layer, field)) in [
            (
                FWPM_LAYER_ALE_AUTH_CONNECT_V4,
                FWPM_CONDITION_IP_LOCAL_INTERFACE,
            ),
            (
                FWPM_LAYER_ALE_AUTH_CONNECT_V6,
                FWPM_CONDITION_IP_LOCAL_INTERFACE,
            ),
            (
                FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V4,
                FWPM_CONDITION_IP_ARRIVAL_INTERFACE,
            ),
            (
                FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V6,
                FWPM_CONDITION_IP_ARRIVAL_INTERFACE,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let filter_key = key(app, i as u8 + 1);
            if op == "verify" {
                let mut current = Owned(null_mut::<FWPM_FILTER0>());
                ok(FwpmFilterGetByKey0(engine.0, &filter_key, &mut current.0))?;
                ensure!(
                    !current.0.is_null()
                        && matches_filter(&*current.0, layer, sub, field, value, app),
                    "missing or inconsistent VPN filter"
                );
                continue;
            }
            let rc = FwpmFilterDeleteByKey0(engine.0, &filter_key);
            if rc != FWP_E_FILTER_NOT_FOUND as u32 {
                ok(rc)?;
            }
            if op == "remove" {
                continue;
            }
            let mut conditions = [
                condition(
                    FWPM_CONDITION_ALE_APP_ID,
                    FWP_MATCH_EQUAL,
                    FWP_BYTE_BLOB_TYPE,
                    FWP_CONDITION_VALUE0_0 { byteBlob: id.0 },
                ),
                condition(
                    field,
                    FWP_MATCH_NOT_EQUAL,
                    FWP_UINT64,
                    FWP_CONDITION_VALUE0_0 { uint64: &mut value },
                ),
                condition(
                    FWPM_CONDITION_FLAGS,
                    FWP_MATCH_FLAGS_NONE_SET,
                    FWP_UINT32,
                    FWP_CONDITION_VALUE0_0 {
                        uint32: FWP_CONDITION_FLAG_IS_LOOPBACK,
                    },
                ),
            ];
            let spec = FWPM_FILTER0 {
                filterKey: filter_key,
                layerKey: layer,
                subLayerKey: sub,
                displayData: display,
                flags: FWPM_FILTER_FLAG_PERSISTENT,
                numFilterConditions: conditions.len() as u32,
                filterCondition: conditions.as_mut_ptr(),
                action: FWPM_ACTION0 {
                    r#type: FWP_ACTION_BLOCK,
                    ..Default::default()
                },
                ..Default::default()
            };
            ok(FwpmFilterAdd0(engine.0, &spec, null_mut(), null_mut()))?;
        }
        if op == "remove" {
            ok(FwpmSubLayerDeleteByKey0(engine.0, &sub))?;
        }
        ok(FwpmTransactionCommit0(engine.0))?;
    }
    Ok(())
}

#[cfg(test)]
#[test]
#[ignore = "uses WFP on a disposable elevated Windows runner and makes TCP connections to GitHub"]
fn wrong_interface_denied() -> Result<()> {
    use std::{
        net::{TcpListener, TcpStream, ToSocketAddrs},
        time::Duration,
    };
    use windows_sys::Win32::NetworkManagement::IpHelper::ConvertInterfaceIndexToLuid;

    // Never target an installed daemon. WFP sees the identity of the unit
    // test executable. Do not alter the host's interfaces or default route.
    ensure!(std::env::var("TNG_WFP_DISPOSABLE").as_deref() == Ok("1"));
    let mut local = NET_LUID_LH::default();
    // SAFETY: local is writable, the API initializes the full LUID.
    let loopback = unsafe {
        ok(ConvertInterfaceIndexToLuid(1, &mut local))?;
        local.Value
    };
    ensure!(loopback >> 48 == 24, "expected a loopback LUID");
    let endpoint = ("github.com", 443)
        .to_socket_addrs()?
        .find(|a| a.is_ipv4() && !a.ip().is_loopback())
        .ok_or_else(|| anyhow::anyhow!("no public IPv4 endpoint"))?;
    let connect = || TcpStream::connect_timeout(&endpoint, Duration::from_secs(8));
    drop(connect()?);
    // Model a VPN with no route to the destination. This exercises the
    // same native policy without requiring a provider or a second NIC.
    transact("install", loopback)?;
    let check = (|| -> Result<()> {
        transact("verify", loopback)?;
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let stream = TcpStream::connect_timeout(&listener.local_addr()?, Duration::from_secs(3))?;
        drop(stream);
        let error = connect()
            .err()
            .ok_or_else(|| anyhow::anyhow!("wrong-interface connection succeeded"))?;
        ensure!(
            error.raw_os_error() == Some(10013),
            "expected WSAEACCES, got {error}"
        );
        Ok(())
    })();
    transact("remove", 0)?;
    check?;
    drop(connect()?);
    Ok(())
}
