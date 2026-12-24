//! Determine the active tables and the log floor from CURRENT. Obsolete files
//! often survive a crash; scanning all of them can undo a compacted deletion.
use crate::{bytes::Cursor, regular, Error, Result};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

#[derive(Default)]
pub(super) struct Manifest {
    pub tables: BTreeMap<u64, u64>,
    pub min_log: u64,
    pub prev_log: u64,
    comparator: bool,
    has_min: bool,
    has_next: bool,
    has_last: bool,
}

impl Manifest {
    pub fn read(dir: &Path) -> Result<Self> {
        let mut current = String::new();
        regular(&dir.join("CURRENT"))?
            .take(128)
            .read_to_string(&mut current)?;
        let name = current
            .strip_suffix('\n')
            .ok_or(Error::Invalid("CURRENT newline"))?;
        let digits = name
            .strip_prefix("MANIFEST-")
            .ok_or(Error::Invalid("CURRENT name"))?;
        if digits.is_empty() || digits.len() > 20 || !digits.bytes().all(|c| c.is_ascii_digit()) {
            return Err(Error::Invalid("CURRENT number"));
        }
        let mut manifest = Manifest::default();
        let mut issues = vec![];
        super::log::records(
            regular(&dir.join(name))?,
            super::log::Tail::Writable,
            &mut issues,
            |data| manifest.edit(data),
        )?;
        if let Some(e) = issues.first() {
            return Err(*e);
        }
        if !(manifest.comparator && manifest.has_min && manifest.has_next && manifest.has_last) {
            return Err(Error::Invalid("incomplete MANIFEST"));
        }
        Ok(manifest)
    }

    fn edit(&mut self, data: &[u8]) -> Result<()> {
        let mut r = Cursor(data);
        while !r.0.is_empty() {
            match r.var()? {
                1 => {
                    let name = r.bytes()?;
                    if !matches!(
                        name,
                        b"leveldb.BytewiseComparator" | b"idb_cmp1" | b"idb_cmp2"
                    ) {
                        return Err(Error::Unsupported("LevelDB comparator"));
                    }
                    self.comparator = true;
                }
                2 => {
                    self.min_log = r.var()?;
                    self.has_min = true;
                }
                3 => {
                    r.var()?;
                    self.has_next = true;
                }
                4 => {
                    r.var()?;
                    self.has_last = true;
                }
                5 => {
                    r.var()?;
                    r.bytes()?;
                } // compaction pointer
                6 => {
                    r.var()?;
                    self.tables.remove(&r.var()?);
                }
                7 => {
                    r.var()?; // level
                    let (number, size) = (r.var()?, r.var()?);
                    r.bytes()?;
                    r.bytes()?; // smallest and largest internal keys
                    self.tables.insert(number, size);
                }
                9 => self.prev_log = r.var()?,
                _ => return Err(Error::Unsupported("MANIFEST edit")),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn version_edits_prune_obsolete_tables() {
        let mut m = Manifest::default();
        m.edit(b"\x01\x08idb_cmp2\x02\x08\x03\x09\x04\x00").unwrap();
        m.edit(&[7, 0, 3, 121, 0, 0, 7, 0, 4, 91, 0, 0]).unwrap();
        m.edit(&[6, 0, 3, 9, 7, 7, 1, 6, 25, 0, 0]).unwrap();
        assert_eq!(m.tables, BTreeMap::from([(4, 91), (6, 25)]));
        assert_eq!((m.min_log, m.prev_log), (8, 7));
        assert!(m.edit(&[7, 0, 1, 255]).is_err());
    }
}
