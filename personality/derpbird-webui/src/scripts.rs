// SPDX-License-Identifier: MIT
use super::webui::RequestError;
use alloc::collections::BTreeMap;
use serde_json::{Value, json};

pub(crate) fn update(current: &Value, request: &Value) -> Result<Value, RequestError> {
    let revision = current["revision"].as_u64().ok_or(RequestError::Storage)?;
    if request["revision"].as_u64() != Some(revision) {
        return Err(RequestError::InvalidArgument);
    }
    let installed = current["items"].as_array().ok_or(RequestError::Storage)?;
    let items = match request["type"].as_str() {
        Some("scripts.file-access") => {
            let id = request["id"]
                .as_str()
                .ok_or(RequestError::InvalidArgument)?;
            let grant = request["granted"]
                .as_bool()
                .ok_or(RequestError::InvalidArgument)?;
            let mut items = installed.clone();
            let item = items
                .iter_mut()
                .find(|item| item["id"].as_str() == Some(id))
                .ok_or(RequestError::InvalidArgument)?;
            if item["fileAccessGranted"].as_bool() == Some(grant) {
                return Ok(current.clone());
            }
            item["fileAccessGranted"] = grant.into();
            items
        }
        Some("scripts.replace") => {
            let input = request["items"]
                .as_array()
                .filter(|v| v.len() <= 256)
                .ok_or(RequestError::InvalidArgument)?;
            let mut previous = BTreeMap::new();
            for item in installed {
                previous.insert(item["id"].as_str().ok_or(RequestError::Storage)?, item);
            }
            let mut items = input.clone();
            for item in &mut items {
                let object = item.as_object_mut().ok_or(RequestError::InvalidArgument)?;
                object.remove("requiredSources");
                object.remove("cachedResources");
                let id = item["id"].as_str().ok_or(RequestError::InvalidArgument)?;
                let saved = previous.remove(id).filter(|old| {
                    ["source", "dependencyRevision", "metadata"]
                        .iter()
                        .all(|key| old[*key] == item[*key])
                });
                item["fileAccessGranted"] = saved
                    .and_then(|old| old["fileAccessGranted"].as_bool())
                    .unwrap_or(false)
                    .into();
                if let Some(old) = saved {
                    for key in ["requiredSources", "cachedResources"] {
                        if let Some(cache) = old.get(key) {
                            item[key] = cache.clone();
                        }
                    }
                }
            }
            items
        }
        _ => return Err(RequestError::UnknownCommand),
    };
    let next =
        json!({"revision":revision.checked_add(1).ok_or(RequestError::Storage)?,"items":items});
    if serde_json::to_vec(&next)
        .map_err(|_| RequestError::InvalidArgument)?
        .len()
        > 16 * 1024 * 1024
    {
        return Err(RequestError::InvalidArgument);
    }
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn editor_cannot_supply_a_dependency_or_keep_file_access_after_code_changes() {
        let saved = json!({"revision":7,"items":[{"id":"a","source":"original","metadata":{},"fileAccessGranted":true,"requiredSources":["saved"]}]});
        let mut edited = saved["items"].clone();
        edited[0]["requiredSources"] = json!(["editor"]);
        let replace = |items| {
            update(
                &saved,
                &json!({"type":"scripts.replace","revision":7,"items":items}),
            )
            .unwrap()
        };
        assert_eq!(replace(edited.clone())["items"], saved["items"]);
        edited[0]["source"] = "changed".into();
        let updated = replace(edited);
        assert!(updated["items"][0].get("requiredSources").is_none());
        assert_eq!(updated["items"][0]["fileAccessGranted"], false);
    }
}
