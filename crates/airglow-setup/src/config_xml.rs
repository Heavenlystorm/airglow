//! Safe merge for LibreHardwareMonitor's `<appSettings>` config file.
//!
//! LibreHardwareMonitor stores its settings in `LibreHardwareMonitor.config` next to
//! the executable. The helper only needs to force the loopback web server on and to
//! start minimized to the tray; every other user setting is preserved.

const SETTINGS: [(&str, &str); 6] = [
    ("runWebServerMenuItem", "true"),
    ("listenerIp", "127.0.0.1"),
    ("listenerPort", "8085"),
    ("startMinMenuItem", "true"),
    ("minTrayMenuItem", "true"),
    ("minCloseMenuItem", "true"),
];

/// Merges Airglow's managed LibreHardwareMonitor settings into an existing config,
/// preserving unrelated settings, comments, newline style, and user-configured auth.
/// Duplicate managed keys are deduplicated so a later `<add>` cannot override `127.0.0.1`.
pub fn merge_lhm_config(existing: Option<&str>, port: u16) -> String {
    let port_text = port.to_string();
    let mut overrides: Vec<(&str, &str)> = SETTINGS.to_vec();
    if let Some(entry) = overrides.iter_mut().find(|(k, _)| *k == "listenerPort") {
        entry.1 = &port_text;
    }

    let source = existing
        .map(|s| s.trim_start_matches('\u{feff}'))
        .unwrap_or("");
    let nl = if source.contains("\r\n") { "\r\n" } else { "\n" };

    if !source.contains("<configuration") {
        return fresh_config(&overrides, nl);
    }

    let Some(app_settings) = find_app_settings(source) else {
        return fresh_config(&overrides, nl);
    };

    match app_settings {
        AppSettingsSpan::SelfClosing { start, end } => {
            let mut block = format!("<appSettings>{nl}");
            for (key, value) in &overrides {
                block.push_str(&format!(
                    "    <add key=\"{}\" value=\"{}\" />{nl}",
                    escape_xml(key),
                    escape_xml(value)
                ));
            }
            block.push_str("  </appSettings>");
            let mut out = String::with_capacity(source.len() + block.len());
            out.push_str(&source[..start]);
            out.push_str(&block);
            out.push_str(&source[end..]);
            ensure_trailing_newline(out, nl)
        }
        AppSettingsSpan::Block {
            body_start,
            close_start,
        } => {
            let body = &source[body_start..close_start];
            let rewritten_body = rewrite_app_settings_body(body, &overrides, nl);
            let mut out = String::with_capacity(source.len() + 256);
            out.push_str(&source[..body_start]);
            out.push_str(&rewritten_body);
            out.push_str(&source[close_start..]);
            ensure_trailing_newline(out, nl)
        }
    }
}

enum AppSettingsSpan {
    SelfClosing { start: usize, end: usize },
    Block { body_start: usize, close_start: usize },
}

/// Finds the first non-comment `<appSettings>` element in `text`.
fn find_app_settings(text: &str) -> Option<AppSettingsSpan> {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if text[i..].starts_with("<!--") {
            let end_rel = text[i + 4..].find("-->")?;
            i += 4 + end_rel + 3;
            continue;
        }
        if text[i..].starts_with("<appSettings") {
            let after_name = i + "<appSettings".len();
            let boundary_ok = bytes
                .get(after_name)
                .is_some_and(|&b| matches!(b, b'>' | b'/' | b' ' | b'\t' | b'\r' | b'\n'));
            if boundary_ok {
                let tag_end = find_tag_end(text, after_name)?;
                let open_slice = &text[i..=tag_end];
                if open_slice.trim_end().ends_with("/>") {
                    return Some(AppSettingsSpan::SelfClosing {
                        start: i,
                        end: tag_end + 1,
                    });
                }
                let body_start = tag_end + 1;
                let close_start = find_closing_tag_outside_comments(text, body_start, "</appSettings>")?;
                return Some(AppSettingsSpan::Block {
                    body_start,
                    close_start,
                });
            }
        }
        i += text[i..].chars().next().map_or(1, char::len_utf8);
    }
    None
}

fn find_closing_tag_outside_comments(text: &str, start: usize, needle: &str) -> Option<usize> {
    let mut i = start;
    while i < text.len() {
        if text[i..].starts_with("<!--") {
            let end_rel = text[i + 4..].find("-->")?;
            i += 4 + end_rel + 3;
            continue;
        }
        if text[i..].starts_with(needle) {
            return Some(i);
        }
        i += text[i..].chars().next().map_or(1, char::len_utf8);
    }
    None
}

/// Finds the index of the closing `>` of an XML tag starting before `from`, respecting quotes.
fn find_tag_end(text: &str, from: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut i = from;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(i),
            None => {}
        }
        i += text[i..].chars().next().map_or(1, char::len_utf8);
    }
    None
}

/// Parses an XML attribute value (e.g., `key` or `value`) from inside a single element tag.
fn extract_attr<'a>(tag: &'a str, attr_name: &str) -> Option<&'a str> {
    let bytes = tag.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        // Advance to whitespace before attribute name.
        if !bytes[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let name_start = i;
        while i < bytes.len()
            && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'-' | b':'))
        {
            i += 1;
        }
        let name = &tag[name_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || (bytes[i] != b'"' && bytes[i] != b'\'') {
            continue;
        }
        let q = bytes[i];
        i += 1;
        let val_start = i;
        while i < bytes.len() && bytes[i] != q {
            i += 1;
        }
        if i >= bytes.len() {
            return None;
        }
        let val = &tag[val_start..i];
        i += 1;
        if name == attr_name {
            return Some(val);
        }
    }
    None
}

struct AddElement<'a> {
    start: usize,
    end: usize,
    key: Option<&'a str>,
    value: Option<&'a str>,
}

/// Scans `<add ... />` and `<add ...>...</add>` elements inside an `<appSettings>` body,
/// skipping XML comments (`<!-- ... -->`) and handling `>` before `/>` accurately.
fn scan_add_elements(body: &str) -> Vec<AddElement<'_>> {
    let mut out = Vec::new();
    let bytes = body.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if body[i..].starts_with("<!--") {
            if let Some(end_rel) = body[i + 4..].find("-->") {
                i += 4 + end_rel + 3;
                continue;
            }
            break;
        }
        if body[i..].starts_with("<add") {
            let after_name = i + 4;
            let boundary_ok = bytes
                .get(after_name)
                .is_some_and(|&b| matches!(b, b'>' | b'/' | b' ' | b'\t' | b'\r' | b'\n'));
            if boundary_ok && let Some(tag_end) = find_tag_end(body, after_name) {
                let open_tag = &body[i..=tag_end];
                let elem_end = if open_tag[..open_tag.len() - 1].trim_end().ends_with('/') {
                    tag_end + 1
                } else if let Some(close_at) =
                    find_closing_tag_outside_comments(body, tag_end + 1, "</add>")
                {
                    close_at + "</add>".len()
                } else {
                    tag_end + 1
                };
                out.push(AddElement {
                    start: i,
                    end: elem_end,
                    key: extract_attr(open_tag, "key"),
                    value: extract_attr(open_tag, "value"),
                });
                i = elem_end;
                continue;
            }
        }
        i += body[i..].chars().next().map_or(1, char::len_utf8);
    }
    out
}

fn rewrite_app_settings_body(body: &str, overrides: &[(&str, &str)], nl: &str) -> String {
    let elements = scan_add_elements(body);
    let mut written = vec![false; overrides.len()];
    let mut out = String::with_capacity(body.len() + 256);
    let mut cursor = 0usize;

    for elem in elements {
        let Some(key) = elem.key else {
            continue;
        };
        let Some(idx) = overrides.iter().position(|(k, _)| *k == key) else {
            continue;
        };
        if !written[idx] {
            out.push_str(&body[cursor..elem.start]);
            out.push_str(&format!(
                "<add key=\"{}\" value=\"{}\" />",
                escape_xml(overrides[idx].0),
                escape_xml(overrides[idx].1)
            ));
            written[idx] = true;
            cursor = elem.end;
        } else {
            // Remove duplicate managed entry (and its surrounding indentation/line ending if standalone).
            let mut trim_start = elem.start;
            while trim_start > cursor
                && matches!(body.as_bytes()[trim_start - 1], b' ' | b'\t')
            {
                trim_start -= 1;
            }
            let mut trim_end = elem.end;
            if body[trim_end..].starts_with("\r\n") {
                trim_end += 2;
            } else if body[trim_end..].starts_with('\n') {
                trim_end += 1;
            }
            out.push_str(&body[cursor..trim_start]);
            cursor = trim_end;
        }
    }
    out.push_str(&body[cursor..]);

    let mut insertions = String::new();
    for (idx, (key, value)) in overrides.iter().enumerate() {
        if !written[idx] {
            insertions.push_str(&format!(
                "    <add key=\"{}\" value=\"{}\" />{nl}",
                escape_xml(key),
                escape_xml(value)
            ));
        }
    }
    if !insertions.is_empty() {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push_str(nl);
        }
        out.push_str(&insertions);
    }
    out
}

fn fresh_config(overrides: &[(&str, &str)], nl: &str) -> String {
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>{nl}<configuration>{nl}  <appSettings>{nl}"
    );
    for (key, value) in overrides {
        out.push_str(&format!(
            "    <add key=\"{}\" value=\"{}\" />{nl}",
            escape_xml(key),
            escape_xml(value)
        ));
    }
    out.push_str(&format!("  </appSettings>{nl}</configuration>{nl}"));
    out
}

fn ensure_trailing_newline(mut text: String, nl: &str) -> String {
    if !text.ends_with('\n') {
        text.push_str(nl);
    }
    text
}

fn escape_xml(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

/// Returns the effective (last-wins, comment-ignoring) `<add>` value for `key` inside `<appSettings>`.
fn config_value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let source = text.trim_start_matches('\u{feff}');
    let AppSettingsSpan::Block {
        body_start,
        close_start,
    } = find_app_settings(source)?
    else {
        return None;
    };
    let body = &source[body_start..close_start];
    let mut found = None;
    for elem in scan_add_elements(body) {
        if elem.key == Some(key) {
            found = elem.value;
        }
    }
    found
}

/// Builds a config for a fresh managed backend.
pub fn fresh_lhm_config(port: u16) -> String {
    let port_text = port.to_string();
    let mut overrides: Vec<(&str, &str)> = SETTINGS.to_vec();
    if let Some(entry) = overrides.iter_mut().find(|(k, _)| *k == "listenerPort") {
        entry.1 = &port_text;
    }
    fresh_config(&overrides, "\n")
}

/// Returns true when a config has the managed server settings. Accepts both lowercase
/// `"true"` and .NET's `bool.ToString()` `"True"` written when LHM saves on exit.
pub fn lhm_config_is_managed(text: &str, port: u16) -> bool {
    config_value(text, "runWebServerMenuItem")
        .is_some_and(|v| v.eq_ignore_ascii_case("true"))
        && config_value(text, "listenerIp") == Some("127.0.0.1")
        && config_value(text, "listenerPort") == Some(port.to_string().as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LHM_PORT;

    #[test]
    fn fresh_config_has_all_managed_keys() {
        let xml = merge_lhm_config(None, LHM_PORT);
        assert!(xml.contains("<add key=\"runWebServerMenuItem\" value=\"true\" />"));
        assert!(xml.contains("<add key=\"listenerIp\" value=\"127.0.0.1\" />"));
        assert!(xml.contains("<add key=\"listenerPort\" value=\"8085\" />"));
        assert!(xml.contains("<add key=\"startMinMenuItem\" value=\"true\" />"));
        assert!(xml.contains("<add key=\"minTrayMenuItem\" value=\"true\" />"));
        assert!(xml.contains("<add key=\"minCloseMenuItem\" value=\"true\" />"));
        assert!(xml.ends_with('\n'));
    }

    #[test]
    fn keeps_unrelated_settings_and_auth() {
        let existing = "\u{feff}<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<configuration>\r\n  <appSettings>\r\n    <add key=\"theme\" value=\"dark\" />\r\n    <add key='runWebServerMenuItem' value='false' />\r\n    <add key=\"authenticationEnabled\" value=\"true\" />\r\n    <add key=\"authenticationUserName\" value=\"me\" />\r\n  </appSettings>\r\n</configuration>";
        let xml = merge_lhm_config(Some(existing), 8085);
        assert!(xml.contains("<add key=\"theme\" value=\"dark\" />"));
        assert!(xml.contains("<add key=\"runWebServerMenuItem\" value=\"true\" />"));
        assert!(!xml.contains("value='false'"));
        assert!(xml.contains("<add key=\"authenticationEnabled\" value=\"true\" />"));
        assert!(xml.contains("<add key=\"authenticationUserName\" value=\"me\" />"));
        assert_eq!(xml.matches("runWebServerMenuItem").count(), 1);
        assert_eq!(xml.matches("listenerPort").count(), 1);
    }

    #[test]
    fn expands_self_closing_settings() {
        let empty = "<?xml version=\"1.0\"?><configuration><appSettings /></configuration>";
        let xml = merge_lhm_config(Some(empty), 8085);
        assert!(xml.contains("value=\"127.0.0.1\" />"));
        assert!(xml.contains("</appSettings>"));
        assert!(!xml.contains("<appSettings />"));
    }

    #[test]
    fn custom_port_is_written() {
        let xml = merge_lhm_config(None, 9999);
        assert!(xml.contains("value=\"9999\" />"));
        assert!(lhm_config_is_managed(&xml, 9999));
        assert!(!lhm_config_is_managed(&xml, 8085));
    }

    #[test]
    fn invalid_existing_config_is_replaced() {
        let xml = merge_lhm_config(Some("not xml"), 8085);
        assert!(xml.contains("<add key=\"runWebServerMenuItem\" value=\"true\" />"));
    }

    #[test]
    fn windows_newlines_are_preserved() {
        let existing = "<configuration>\r\n<appSettings>\r\n<add key=\"theme\" value=\"x\" />\r\n</appSettings>\r\n</configuration>";
        let xml = merge_lhm_config(Some(existing), 8085);
        assert!(xml.contains("<add key=\"theme\" value=\"x\" />"));
        assert!(xml.contains("<add key=\"listenerIp\" value=\"127.0.0.1\" />\r\n"));
        assert!(xml.ends_with("\r\n"));
        assert!(!xml.replace("\r\n", "").contains('\n'));
    }

    #[test]
    fn explicit_closing_add_element_does_not_swallow_siblings() {
        let existing = "<configuration>\n  <appSettings>\n    <add key=\"listenerIp\" value=\"0.0.0.0\"></add>\n    <add key=\"theme\" value=\"dark\" />\n    <add key=\"customKey\" value=\"keep\" />\n  </appSettings>\n</configuration>\n";
        let xml = merge_lhm_config(Some(existing), 8085);
        assert!(xml.contains("<add key=\"listenerIp\" value=\"127.0.0.1\" />"));
        assert!(xml.contains("<add key=\"theme\" value=\"dark\" />"));
        assert!(xml.contains("<add key=\"customKey\" value=\"keep\" />"));
    }

    #[test]
    fn comments_are_ignored_and_duplicate_keys_are_deduplicated() {
        let existing = "<configuration>\n  <appSettings>\n    <!-- <add key=\"listenerIp\" value=\"0.0.0.0\" /> -->\n    <add key=\"listenerIp\" value=\"127.0.0.1\" />\n    <add key=\"theme\" value=\"dark\" />\n    <add key=\"listenerIp\" value=\"0.0.0.0\" />\n  </appSettings>\n</configuration>\n";
        let xml = merge_lhm_config(Some(existing), 8085);
        assert!(xml.contains("<!-- <add key=\"listenerIp\" value=\"0.0.0.0\" /> -->"));
        assert!(xml.contains("<add key=\"theme\" value=\"dark\" />"));
        assert!(lhm_config_is_managed(&xml, 8085));
        assert_eq!(config_value(&xml, "listenerIp"), Some("127.0.0.1"));
        // Only one live listenerIp entry outside the comment.
        assert_eq!(xml.matches("key=\"listenerIp\"").count(), 2);
    }

    #[test]
    fn accepts_dotnet_capitalized_true_written_on_lhm_exit() {
        let dotnet_saved = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<configuration>\r\n  <appSettings>\r\n    <add value=\"True\" key=\"runWebServerMenuItem\" />\r\n    <add key=\"listenerIp\" value=\"127.0.0.1\" />\r\n    <add key=\"listenerPort\" value=\"8085\" />\r\n  </appSettings>\r\n</configuration>\r\n";
        assert!(lhm_config_is_managed(dotnet_saved, 8085));
    }
}
