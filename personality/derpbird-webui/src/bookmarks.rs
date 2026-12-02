// SPDX-License-Identifier: MIT
use super::webui::RequestError;
use alloc::{format, vec::Vec};
use serde_json::{Value, json};

type Result<T> = core::result::Result<T, RequestError>;

fn locate(items: &[Value], id: &str) -> Option<Vec<usize>> {
    for (index, item) in items.iter().enumerate() {
        if item["id"].as_str() == Some(id) {
            return Some(alloc::vec![index]);
        }
        if let Some(mut path) = item["children"].as_array().and_then(|v| locate(v, id)) {
            path.insert(0, index);
            return Some(path);
        }
    }
    None
}

fn folder<'a>(mut items: &'a mut Vec<Value>, path: &[usize]) -> Result<&'a mut Vec<Value>> {
    for &index in path {
        items = items
            .get_mut(index)
            .and_then(|v| v.get_mut("children"))
            .and_then(Value::as_array_mut)
            .ok_or(RequestError::InvalidArgument)?;
    }
    Ok(items)
}

/// Apply a collection page message to a transaction copy. Publish only after
/// the profile has stored the resulting tree and its monotonic ID counter.
pub fn change(stored: &Value, message: &str, data: &Value) -> Result<Value> {
    let mut next = stored.clone();
    let sequence = next["sequence"].as_u64().ok_or(RequestError::Storage)?;
    let items = next["items"].as_array_mut().ok_or(RequestError::Storage)?;
    let find = |key| -> Result<Option<Vec<usize>>> {
        data.get(key)
            .map(|id| {
                id.as_str()
                    .and_then(|id| locate(items, id))
                    .ok_or(RequestError::InvalidArgument)
            })
            .transpose()
    };
    let path = find("id")?;
    let target = find("targetFolderId")?.unwrap_or_default();
    if target.len() >= 32 || path.as_ref().is_some_and(|p| target.starts_with(p)) {
        return Err(RequestError::InvalidArgument);
    }
    let moving = message == "moveItem" || data["move"].as_bool() == Some(true);
    let mut insertion = data["index"]
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(usize::MAX);
    if message == "moveItem" && data["index"].as_u64().is_none() {
        return Err(RequestError::InvalidArgument);
    }
    let mut target = target;
    let mut item = if let Some(path) = path {
        let (&index, parent) = path.split_last().ok_or(RequestError::InvalidArgument)?;
        let siblings = folder(items, parent)?;
        let item = siblings.remove(index);
        if message == "removeBookmark" {
            return Ok(next);
        }
        if !moving {
            target = parent.to_vec();
            insertion = index;
        } else if target.as_slice() == parent && insertion > index {
            insertion -= 1;
        } else if target.starts_with(parent)
            && target.len() > parent.len()
            && target[parent.len()] > index
        {
            target[parent.len()] -= 1;
        }
        item
    } else {
        if message != "saveBookmark" {
            return Err(RequestError::InvalidArgument);
        }
        json!({"id":format!("bookmark-{sequence}")})
    };
    if message == "saveBookmark" {
        let kind = data["type"].as_str().ok_or(RequestError::InvalidArgument)?;
        if item["type"].as_str().is_some_and(|old| old != kind) {
            return Err(RequestError::InvalidArgument);
        }
        let title = data["title"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or(RequestError::InvalidArgument)?;
        item["title"] = title.into();
        item["type"] = kind.into();
        match kind {
            "folder" if item["children"].is_null() => item["children"] = json!([]),
            "folder" => {}
            "bookmark" => {
                item["url"] = data["url"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or(RequestError::InvalidArgument)?
                    .into()
            }
            _ => return Err(RequestError::InvalidArgument),
        }
    } else if message != "moveItem" {
        return Err(RequestError::InvalidArgument);
    }
    let siblings = folder(items, &target)?;
    siblings.insert(insertion.min(siblings.len()), item);
    if data.get("id").is_none() {
        next["sequence"] = sequence.checked_add(1).ok_or(RequestError::Storage)?.into();
    }
    Ok(next)
}

pub fn suggest(entries: &[Value], needle: &str, results: &mut Vec<Value>) {
    for entry in entries {
        if results.len() >= 8 {
            return;
        }
        if let Some(children) = entry["children"].as_array() {
            suggest(children, needle, results);
        } else if let (Some(url), Some(title)) = (entry["url"].as_str(), entry["title"].as_str()) {
            if (title.to_lowercase().contains(needle) || url.to_lowercase().contains(needle))
                && !results
                    .iter()
                    .any(|item| item["text"].as_str() == Some(url))
            {
                results.push(json!({"text":url,"title":title,"source":"bookmark"}));
            }
        }
    }
}

pub fn change_bytes(input: &[u8]) -> Result<Vec<u8>> {
    let request: Value =
        serde_json::from_slice(input).map_err(|_| RequestError::InvalidArgument)?;
    let message = request["message"]
        .as_str()
        .ok_or(RequestError::InvalidArgument)?;
    let updated = change(&request["tree"], message, &request["data"])?;
    serde_json::to_vec(&updated).map_err(|_| RequestError::Storage)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reorder_uses_position_before_removal() {
        let mut tree = json!({"sequence":1, "items":[]});
        for name in ["A", "B", "C"] {
            tree = change(
                &tree,
                "saveBookmark",
                &json!({"type":"folder","title":name}),
            )
            .unwrap();
        }
        let reordered = change(&tree, "moveItem", &json!({"id":"bookmark-1","index":2})).unwrap();
        let titles: Vec<_> = reordered["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["title"].as_str().unwrap())
            .collect();
        assert_eq!(titles, ["B", "A", "C"]);
    }

    #[test]
    fn move_into_later_sibling_keeps_identity_and_rejects_cycles() {
        let initial = json!({"sequence":1,"items":[]});
        let folder = |title| json!({"type":"folder","title":title});
        let one = change(&initial, "saveBookmark", &folder("First")).unwrap();
        let two = change(&one, "saveBookmark", &folder("Second")).unwrap();
        let moved = change(
            &two,
            "moveItem",
            &json!({"id":"bookmark-1","targetFolderId":"bookmark-2","index":0}),
        )
        .unwrap();
        assert_eq!(moved["items"][0]["children"][0]["id"], "bookmark-1");
        assert!(
            change(
                &moved,
                "moveItem",
                &json!({"id":"bookmark-2","targetFolderId":"bookmark-1","index":0})
            )
            .is_err()
        );
        let removed = change(&moved, "removeBookmark", &json!({"id":"bookmark-2"})).unwrap();
        assert_eq!(removed, json!({"sequence":3,"items":[]}));
    }
}
