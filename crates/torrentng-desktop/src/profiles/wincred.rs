//! Only the Generic Credential selected by the exact saved endpoint is read.
use sha2::{Digest, Sha256};

pub(super) fn target(url: &str) -> String {
    // Credential Manager folds case. HTTP path components can distinguish it.
    use std::fmt::Write;
    let mut address = String::from("TorrentNG:");
    for b in Sha256::digest(url.as_bytes()) {
        write!(&mut address, "{b:02x}").expect("writing into a String");
    }
    address
}

fn decode(bytes: &[u8]) -> Result<String, String> {
    // Credentials added in the Windows GUI are UTF-16LE. Tokens are ASCII.
    let bytes = bytes.strip_suffix(&[0, 0]).unwrap_or(bytes);
    let (pairs, tail) = bytes.as_chunks::<2>();
    if pairs.is_empty()
        || !tail.is_empty()
        || !pairs.iter().all(|p| p[1] == 0 && p[0].is_ascii_graphic())
    {
        return Err("Expected a single token in Windows Credential Manager.".into());
    }
    Ok(pairs.iter().map(|p| char::from(p[0])).collect())
}

#[cfg(windows)]
pub(super) fn read(url: &str) -> Result<String, String> {
    use windows_sys::Win32::Security::Credentials::{
        CredFree, CredReadW, CREDENTIALW, CRED_MAX_CREDENTIAL_BLOB_SIZE, CRED_TYPE_GENERIC,
    };
    let name: Vec<u16> = target(url).encode_utf16().chain([0]).collect();
    let mut entry: *mut CREDENTIALW = std::ptr::null_mut();
    // SAFETY: name is NUL-terminated and the out pointer remains valid. A
    // successful call owns one allocation including the bounded blob. Copy
    // the decoded token before freeing the entire allocation exactly once.
    unsafe {
        if CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut entry) == 0 || entry.is_null() {
            return Err(
                "Check the Generic Credential for this server in Credential Manager.".into(),
            );
        }
        let blob = (*entry).CredentialBlob;
        let size = (*entry).CredentialBlobSize;
        let result = if blob.is_null() || size == 0 || size > CRED_MAX_CREDENTIAL_BLOB_SIZE {
            Err("Missing or invalid Windows credential.".into())
        } else {
            decode(std::slice::from_raw_parts(blob, size as usize))
        };
        CredFree(entry.cast());
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn windows_targets_distinguish_paths_and_accept_only_one_token() {
        let name = target("https://example.invalid/Team");
        assert_eq!(
            name,
            "TorrentNG:f5123a9bc5f47eb107ec3d5a95a9b7dca74c04cb53c631b68a907ae4fad098c2"
        );
        assert_ne!(name, target("https://example.invalid/team"));
        assert_eq!(decode(b"a\x00b\x00").unwrap(), "ab");
        assert_eq!(decode(b"a\x00b\x00\x00\x00").unwrap(), "ab");
        for invalid in [
            &b""[..],
            b"a",
            b" \x00",
            b"a\x00\x00\x00b\x00",
            b"\xff\x00",
            b"a\x01",
        ] {
            assert!(decode(invalid).is_err());
        }
    }
}
