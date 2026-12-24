//! The browser checks the database blocks, not every external blob. Verify
//! Notes images and version data under their actual content addresses. A
//! damaged item should hold back only documents which refer to that key.
use crate::{regular, Blob, Profile, Record, Unread, Value};
use ihn_app::store::{sv, DB_NAME};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Read;

pub(super) fn check(p: &mut Profile) {
    for db in p.databases.iter_mut().filter(|d| d.name == DB_NAME) {
        for store in db.stores.iter_mut().filter(|s| s.name == "assets") {
            store.records.retain(|row| {
                if valid(row, &p.blobs, &p.inline_blobs) {
                    return true;
                }
                p.unread.push(Unread {
                    origin: db.origin.clone(),
                    database: db.name.clone(),
                    store: Some(store.name.clone()),
                    key: Some(row.key.clone()),
                });
                false
            });
        }
    }
}

fn valid(row: &Record, blobs: &[Blob], inline: &BTreeMap<usize, Vec<u8>>) -> bool {
    let Value::Blob { obj, mime, .. } = row.value.get("blob") else {
        // A reference can arrive before the corresponding attachment.
        return true;
    };
    // A PDF source may be keyed by origin, recovered revision or an
    // earlier PDF from which pages were rebuilt. Never test those as images.
    let addressed = |mime: &str| mime.starts_with("image/") || mime == "application/x-ihn6-version";
    if !addressed(mime) && !row.value.get("mime").as_str().is_some_and(addressed) {
        return true;
    }
    let Some(key) = row
        .key
        .as_str()
        .filter(|k| k.len() == 64)
        .and_then(sv::unhex)
    else {
        return true;
    };
    let i = *obj as usize;
    let Some(blob) = blobs.get(i) else {
        return false;
    };
    let mut digest = Sha256::new();
    if let Some(path) = &blob.path {
        let Ok(file) = regular(path) else {
            return false;
        };
        // Bounded streaming, including on 32-bit Android. Notice a file
        // shortened or extended after the external object was decoded.
        let mut reader = file.take(blob.size.saturating_add(1));
        if std::io::copy(&mut reader, &mut digest).ok() != Some(blob.size) {
            return false;
        }
    } else if blob.size > 0 {
        let Some(bytes) = inline.get(&i).filter(|b| b.len() as u64 == blob.size) else {
            return false;
        };
        digest.update(bytes);
    }
    digest.finalize()[..] == key
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(data: &[u8], mime: &str, declared: &str) -> (Record, Blob) {
        let handle = Value::Blob {
            obj: 0,
            size: data.len() as f64,
            mime: mime.into(),
        };
        let row = Record {
            key: Value::Str(sv::hex(&Sha256::digest(data))),
            value: Value::obj([("blob", handle), ("mime", declared.into())]),
        };
        let blob = Blob {
            path: None,
            size: data.len() as u64,
            mime: mime.into(),
        };
        (row, blob)
    }

    #[test]
    fn inline_content_is_verified_even_when_only_the_record_has_the_mime() {
        for (mime, declared) in [
            ("image/png", ""),
            ("", "image/jpeg"),
            ("application/x-ihn6-version", ""),
        ] {
            let (row, blob) = asset(b"intact", mime, declared);
            let blobs = [blob];
            let mut inline = BTreeMap::new();
            assert!(!valid(&row, &blobs, &inline));
            inline.insert(0, b"intact".to_vec());
            assert!(valid(&row, &blobs, &inline));
            inline.insert(0, b"broken".to_vec());
            assert!(!valid(&row, &blobs, &inline));
        }
    }

    #[test]
    fn pdf_recovery_keys_and_reference_only_records_do_not_name_bytes() {
        let (mut row, blob) = asset(b"old", "application/pdf", "application/pdf");
        let inline = BTreeMap::from([(0, b"new".to_vec())]);
        assert!(valid(&row, &[blob], &inline));
        row.value = Value::obj([("refs", 1.0.into())]);
        assert!(valid(&row, &[], &inline));
    }

    #[test]
    fn empty_content_needs_its_own_address_and_a_real_handle() {
        let (mut row, blob) = asset(b"", "image/png", "");
        let blobs = [blob];
        let inline = BTreeMap::new();
        assert!(!valid(&row, &[], &inline));
        assert!(valid(&row, &blobs, &inline));
        row.key = Value::Str("0".repeat(64));
        assert!(!valid(&row, &blobs, &inline));
    }
}
