// SPDX-License-Identifier: MIT
use super::webui::RequestError;
use alloc::string::String;

pub(crate) fn dynamic_rules(text: &str) -> Result<String, RequestError> {
    if text.len() > 64 * 1024 {
        return Err(RequestError::InvalidArgument);
    }
    let mut result = String::new();
    for (index, line) in text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('!'))
        .enumerate()
    {
        let mut fields = line.split_whitespace();
        let (Some(source), Some(destination), Some(kind), Some(action), None) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        ) else {
            return Err(RequestError::InvalidArgument);
        };
        let valid_host = |host: &str| {
            host.len() <= 253
                && host
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"*._:[]%-".contains(&b))
        };
        if index >= 1024
            || !valid_host(source)
            || !valid_host(destination)
            || !matches!(
                kind,
                "*" | "inline-script" | "1p-script" | "3p-script" | "3p-frame" | "image" | "3p"
            )
            || !matches!(action, "block" | "allow" | "noop")
            || (destination != "*" && kind != "*")
        {
            return Err(RequestError::InvalidArgument);
        }
        for field in [source, destination, kind] {
            result.push_str(field);
            result.push(' ');
        }
        result.push_str(action);
        result.push('\n');
    }
    if result.len() > 65536 {
        return Err(RequestError::InvalidArgument);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn normalize_and_reject_invalid_destination_type_pair() {
        assert_eq!(
            dynamic_rules(" ! header\n *  tracker.test * block\nsite.test * 3p-script noop")
                .unwrap(),
            "* tracker.test * block\nsite.test * 3p-script noop\n"
        );
        assert!(dynamic_rules("* tracker.test image allow").is_err());
    }
}
