// SPDX-License-Identifier: MIT
use super::webui::RequestError;
use alloc::collections::BTreeSet;
use serde_json::{Value, json};

pub(crate) fn replace(current: &Value, request: &Value) -> Result<Value, RequestError> {
    let invalid = RequestError::InvalidArgument;
    let revision = current["revision"].as_u64().ok_or(RequestError::Storage)?;
    if request["revision"].as_u64() != Some(revision) {
        return Err(invalid);
    }
    let items = request["items"]
        .as_array()
        .ok_or(RequestError::InvalidArgument)?;
    if items.len() > 256 {
        return Err(invalid);
    }
    let mut ids = BTreeSet::new();
    let mut bytes = 0usize;
    for item in items {
        let id = item["id"].as_str().ok_or(RequestError::InvalidArgument)?;
        let name = item["name"].as_str().ok_or(RequestError::InvalidArgument)?;
        if id.is_empty()
            || id.len() > 128
            || !ids.insert(id)
            || name.is_empty()
            || name.len() > 512
            || !item["enabled"].is_boolean()
            || !item["sections"].is_array()
        {
            return Err(invalid);
        }
        bytes += item["source"]
            .as_str()
            .ok_or(RequestError::InvalidArgument)?
            .len();
        if let Some(imports) = item.get("imports") {
            let imports = imports.as_object().ok_or(RequestError::InvalidArgument)?;
            if imports.len() > 32 {
                return Err(invalid);
            }
            for entry in imports.values() {
                let source = entry["source"]
                    .as_str()
                    .ok_or(RequestError::InvalidArgument)?;
                if source.contains('\0') {
                    return Err(invalid);
                }
                bytes += source.len();
            }
        }
        if bytes > 2 * 1024 * 1024 {
            return Err(invalid);
        }
        if let Some(hash) = item.get("dependencyRevision") {
            let hash = hash.as_str().ok_or(RequestError::InvalidArgument)?;
            if hash.len() != 64
                || !hash
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err(invalid);
            }
        }
        if let Some(config) = item.get("usercss") {
            let values = config["values"]
                .as_object()
                .ok_or(RequestError::InvalidArgument)?;
            if values.len() > 128
                || serde_json::to_vec(values)
                    .map_err(|_| RequestError::InvalidArgument)?
                    .len()
                    > 65536
                || values.iter().any(|(key, value)| {
                    key.is_empty()
                        || key.len() > 128
                        || !key
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                        || !(value.is_number() || value.is_string())
                })
            {
                return Err(invalid);
            }
        }
    }
    let result =
        json!({"revision":revision.checked_add(1).ok_or(RequestError::Storage)?,"items":items});
    if serde_json::to_vec(&result)
        .map_err(|_| RequestError::InvalidArgument)?
        .len()
        > 8 * 1024 * 1024
    {
        return Err(invalid);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_stale_replacements_and_duplicate_disabled_ids() {
        let saved = json!({"revision":4,"items":[]});
        let item =
            json!({"id":"night","name":"Night","enabled":false,"source":"body {}","sections":[]});
        let updated = replace(&saved, &json!({"revision":4,"items":[item]})).unwrap();
        assert_eq!(updated["revision"], 5);
        assert!(replace(&updated, &json!({"revision":4,"items":[]})).is_err());
        assert!(replace(&updated, &json!({"revision":5,"items":[item,item]})).is_err());
    }
}
