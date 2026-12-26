use crate::atomic;
use mijia_service::{Error, Result, commit::Record};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub(super) fn directory(root: &Path) -> Result<PathBuf> {
    let dir = root.join("pending");
    atomic::directory(&dir)?;
    Ok(dir)
}

/// Reject unknown fields and duplicate/malformed operation identities before
/// replacement. There is no storage slot for an RPC payload or login code.
pub(super) fn validate(doc: &Value) -> Result<()> {
    let items = doc.as_object().ok_or(Error::Storage("invalid journal"))?;
    for (key, item) in items {
        let record: Record = serde_json::from_value(item.clone())
            .map_err(|_| Error::Storage("invalid pending record"))?;
        record.validate()?;
        if record.operation.to_string() != *key
            || serde_json::to_value(&record).ok().as_ref() != Some(item)
        {
            return Err(Error::Storage("invalid recovery record"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rehearsal_journal_has_a_valid_record_and_stable_identity() {
        let mut doc: Value =
            serde_json::from_str(include_str!("../../../tests/fixtures/hub/pending.json")).unwrap();
        validate(&doc).unwrap();
        let id = "00000000-0000-4000-8000-000000000002";
        assert_eq!(doc[id]["confirmed"], false);
        doc[id]["operation"] = serde_json::json!("00000000-0000-4000-8000-000000000003");
        assert!(validate(&doc).is_err());
    }
}
