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

/// Decodes `LibreHardwareMonitor.config` bytes supporting UTF-8 (with or without BOM),
/// UTF-16LE (with BOM or ASCII `<` heuristic), and UTF-16BE (with BOM or ASCII `<` heuristic).
pub fn decode_config_bytes(bytes: &[u8]) -> Result<String, String> {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return std::str::from_utf8(rest)
            .map(str::to_string)
            .map_err(|e| format!("invalid UTF-8 after BOM: {e}"));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        if !rest.len().is_multiple_of(2) {
            return Err("truncated UTF-16LE byte stream (odd length)".to_string());
        }
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        return String::from_utf16(&units).map_err(|e| format!("invalid UTF-16LE: {e}"));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        if !rest.len().is_multiple_of(2) {
            return Err("truncated UTF-16BE byte stream (odd length)".to_string());
        }
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes(*c))
            .collect();
        return String::from_utf16(&units).map_err(|e| format!("invalid UTF-16BE: {e}"));
    }
    if bytes.len() >= 4 && bytes.len().is_multiple_of(2) && bytes[0] == b'<' && bytes[1] == 0 {
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        return String::from_utf16(&units).map_err(|e| format!("invalid UTF-16LE: {e}"));
    }
    if bytes.len() >= 4 && bytes.len().is_multiple_of(2) && bytes[0] == 0 && bytes[1] == b'<' {
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes(*c))
            .collect();
        return String::from_utf16(&units).map_err(|e| format!("invalid UTF-16BE: {e}"));
    }
    std::str::from_utf8(bytes)
        .map(str::to_string)
        .map_err(|e| format!("invalid UTF-8: {e}"))
}

/// Merges Airglow's managed LibreHardwareMonitor settings into an existing config,
/// preserving unrelated settings, comments, newline style, and user-configured auth.
/// Duplicate managed keys and `<remove>` entries for managed keys are cleaned up, and
/// managed keys are always placed after any `<clear />` so `.NET` sees the managed values.
pub fn merge_lhm_config(existing: Option<&str>, port: u16) -> String {
    existing
        .and_then(|text| merge_existing_lhm_config(text, port))
        .unwrap_or_else(|| fresh_lhm_config(port))
}

/// Never silently synthesize settings during a repair. The installer needs to
/// preserve the exact input bytes first when a section is truncated.
pub(crate) fn merge_existing_lhm_config(existing: &str, port: u16) -> Option<String> {
    let port_text = port.to_string();
    let mut overrides: Vec<(&str, &str)> = SETTINGS.to_vec();
    if let Some(entry) = overrides.iter_mut().find(|(k, _)| *k == "listenerPort") {
        entry.1 = &port_text;
    }

    let source = existing.trim_start_matches('\u{feff}');
    let nl = if source.contains("\r\n") { "\r\n" } else { "\n" };

    let cfg_span = find_element_span(source, "configuration").ok()??;

    if let ElementSpan::SelfClosing { start, end } = cfg_span {
        let block = render_app_settings_block(&overrides, nl);
        let replacement = format!("<configuration>{nl}  {block}{nl}</configuration>");
        let mut out = String::with_capacity(source.len() + replacement.len());
        out.push_str(&source[..start]);
        out.push_str(&replacement);
        out.push_str(&source[end..]);
        return Some(ensure_trailing_newline(out, nl));
    }

    let Some(app_settings) = find_element_span(source, "appSettings").ok()? else {
        let ElementSpan::Block {
            close_start: cfg_close_start,
            ..
        } = cfg_span
        else {
            return None;
        };
        let block = render_app_settings_block(&overrides, nl);
        let mut out = String::with_capacity(source.len() + block.len() + 16);
        out.push_str(&source[..cfg_close_start]);
        if !out.is_empty() && !out.ends_with('\n') {
            let trimmed_len = out.trim_end_matches([' ', '\t']).len();
            if trimmed_len < out.len() && out[..trimmed_len].ends_with('\n') {
                out.truncate(trimmed_len);
            } else {
                out.push_str(nl);
            }
        }
        out.push_str("  ");
        out.push_str(&block);
        out.push_str(nl);
        out.push_str(&source[cfg_close_start..]);
        return Some(ensure_trailing_newline(out, nl));
    };

    Some(match app_settings {
        ElementSpan::SelfClosing { start, end } => {
            let block = render_app_settings_block(&overrides, nl);
            let mut out = String::with_capacity(source.len() + block.len());
            out.push_str(&source[..start]);
            out.push_str(&block);
            out.push_str(&source[end..]);
            ensure_trailing_newline(out, nl)
        }
        ElementSpan::Block {
            body_start,
            close_start,
        } => {
            let body = &source[body_start..close_start];
            let rewritten_body = rewrite_app_settings_body(body, &overrides, nl)?;
            let mut out = String::with_capacity(source.len() + 256);
            out.push_str(&source[..body_start]);
            out.push_str(&rewritten_body);
            out.push_str(&source[close_start..]);
            ensure_trailing_newline(out, nl)
        }
    })
}

fn render_app_settings_block(overrides: &[(&str, &str)], nl: &str) -> String {
    let mut block = format!("<appSettings>{nl}");
    for (key, value) in overrides {
        block.push_str(&format!(
            "    <add key=\"{}\" value=\"{}\" />{nl}",
            escape_xml(key),
            escape_xml(value)
        ));
    }
    block.push_str("  </appSettings>");
    block
}

enum ElementSpan {
    SelfClosing { start: usize, end: usize },
    Block { body_start: usize, close_start: usize },
}

/// Skips `<!-- ... -->` XML comments and `<![CDATA[ ... ]]>` sections at `text[i..]`.
/// Returns `Ok(Some(next_index))` if skipped, `Ok(None)` if not at a comment/CDATA,
/// or `Err(())` if an unclosed comment/CDATA reaches EOF.
fn skip_comment_or_cdata(text: &str, i: usize) -> Result<Option<usize>, ()> {
    if text[i..].starts_with("<!--") {
        let end_rel = text[i + 4..].find("-->").ok_or(())?;
        return Ok(Some(i + 4 + end_rel + 3));
    }
    if text[i..].starts_with("<![CDATA[") {
        let end_rel = text[i + 9..].find("]]>").ok_or(())?;
        return Ok(Some(i + 9 + end_rel + 3));
    }
    Ok(None)
}

/// Matches `</{tag_name}` followed by optional ASCII whitespace and `'>'` at `text[at..]`,
/// returning the byte offset immediately after `'>'`.
fn match_closing_tag(text: &str, at: usize, tag_name: &str) -> Option<usize> {
    let rest = text.get(at..)?.strip_prefix("</")?.strip_prefix(tag_name)?;
    let trimmed = rest.trim_start_matches(|c: char| c.is_ascii_whitespace());
    if trimmed.starts_with('>') {
        let ws_len = rest.len() - trimmed.len();
        Some(at + 2 + tag_name.len() + ws_len + 1)
    } else {
        None
    }
}

/// Distinguish an absent section (safe to insert) from a truncated one.
fn find_element_span(text: &str, tag_name: &str) -> Result<Option<ElementSpan>, ()> {
    let bytes = text.as_bytes();
    let open_prefix = format!("<{tag_name}");
    let mut i = 0usize;
    while i < bytes.len() {
        if let Some(next) = skip_comment_or_cdata(text, i)? {
            i = next;
            continue;
        }
        if text[i..].starts_with(&open_prefix) {
            let after_name = i + open_prefix.len();
            let boundary_ok = bytes
                .get(after_name)
                .is_some_and(|&b| matches!(b, b'>' | b'/' | b' ' | b'\t' | b'\r' | b'\n'));
            if boundary_ok {
                let tag_end = find_tag_end(text, after_name).ok_or(())?;
                let open_slice = &text[i..=tag_end];
                if open_slice[..open_slice.len() - 1].trim_end().ends_with('/') {
                    return Ok(Some(ElementSpan::SelfClosing {
                        start: i,
                        end: tag_end + 1,
                    }));
                }
                let body_start = tag_end + 1;
                let (close_start, _) = find_closing_tag_span(text, body_start, tag_name).ok_or(())?;
                return Ok(Some(ElementSpan::Block {
                    body_start,
                    close_start,
                }));
            }
        }
        i += text[i..].chars().next().map_or(1, char::len_utf8);
    }
    Ok(None)
}

fn find_closing_tag_span(text: &str, start: usize, tag_name: &str) -> Option<(usize, usize)> {
    let mut i = start;
    while i < text.len() {
        match skip_comment_or_cdata(text, i) {
            Ok(Some(next)) => {
                i = next;
                continue;
            }
            Err(()) => return None,
            Ok(None) => {}
        }
        if let Some(close_end) = match_closing_tag(text, i, tag_name) {
            return Some((i, close_end));
        }
        // A missing closing tag must not consume the next setting as content.
        if text.as_bytes()[i] == b'<' && matches!(tag_name, "add" | "remove" | "clear") {
            return None;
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
        if b == b'<' {
            return None;
        }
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsItemKind {
    Add,
    Remove,
    Clear,
}

struct SettingsItem<'a> {
    kind: SettingsItemKind,
    start: usize,
    end: usize,
    key: Option<&'a str>,
    value: Option<&'a str>,
}

/// Scans `<add ...>`, `<remove ...>`, and `<clear ...>` elements inside an `<appSettings>`
/// body, skipping XML comments (`<!-- ... -->`) and `<![CDATA[ ... ]]>` sections and
/// accepting optional whitespace before `>` in closing tags (`</add >`).
fn scan_settings_items(body: &str) -> Option<Vec<SettingsItem<'_>>> {
    let mut out = Vec::new();
    let bytes = body.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if let Some(next) = skip_comment_or_cdata(body, i).ok()? {
            i = next;
            continue;
        }
        let matched_tag = [
            ("add", SettingsItemKind::Add),
            ("remove", SettingsItemKind::Remove),
            ("clear", SettingsItemKind::Clear),
        ]
        .into_iter()
        .find(|(name, _)| {
            let pfx_len = 1 + name.len();
            body[i..].starts_with('<')
                && body[i + 1..].starts_with(name)
                && bytes
                    .get(i + pfx_len)
                    .is_some_and(|&b| matches!(b, b'>' | b'/' | b' ' | b'\t' | b'\r' | b'\n'))
        });
        if let Some((tag_name, kind)) = matched_tag {
            let after_name = i + 1 + tag_name.len();
            let tag_end = find_tag_end(body, after_name)?;
            let open_tag = &body[i..=tag_end];
            let elem_end = if open_tag[..open_tag.len() - 1].trim_end().ends_with('/') {
                tag_end + 1
            } else {
                find_closing_tag_span(body, tag_end + 1, tag_name)?.1
            };
            out.push(SettingsItem {
                kind,
                start: i,
                end: elem_end,
                key: extract_attr(open_tag, "key"),
                value: extract_attr(open_tag, "value"),
            });
            i = elem_end;
            continue;
        }
        i += body[i..].chars().next().map_or(1, char::len_utf8);
    }
    Some(out)
}

fn trim_removed_element_span(body: &str, cursor: usize, start: usize, end: usize) -> (usize, usize) {
    let mut trim_start = start;
    while trim_start > cursor && matches!(body.as_bytes()[trim_start - 1], b' ' | b'\t') {
        trim_start -= 1;
    }
    let mut trim_end = end;
    if body[trim_end..].starts_with("\r\n") {
        trim_end += 2;
    } else if body[trim_end..].starts_with('\n') {
        trim_end += 1;
    }
    (trim_start, trim_end)
}

fn rewrite_app_settings_body(body: &str, overrides: &[(&str, &str)], nl: &str) -> Option<String> {
    let items = scan_settings_items(body)?;
    let last_clear_end = items
        .iter()
        .filter(|it| it.kind == SettingsItemKind::Clear)
        .map(|it| it.end)
        .next_back()
        .unwrap_or(0);
    let mut written = vec![false; overrides.len()];
    let mut out = String::with_capacity(body.len() + 256);
    let mut cursor = 0usize;

    for elem in items {
        if elem.kind == SettingsItemKind::Clear {
            continue;
        }
        let Some(key) = elem.key else {
            continue;
        };
        let Some(idx) = overrides.iter().position(|(k, _)| *k == key) else {
            continue;
        };
        let should_remove =
            elem.kind == SettingsItemKind::Remove || elem.start < last_clear_end || written[idx];
        if should_remove {
            let (trim_start, trim_end) =
                trim_removed_element_span(body, cursor, elem.start, elem.end);
            out.push_str(&body[cursor..trim_start]);
            cursor = trim_end;
        } else {
            out.push_str(&body[cursor..elem.start]);
            out.push_str(&format!(
                "<add key=\"{}\" value=\"{}\" />",
                escape_xml(overrides[idx].0),
                escape_xml(overrides[idx].1)
            ));
            written[idx] = true;
            cursor = elem.end;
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
            let trimmed_len = out.trim_end_matches([' ', '\t']).len();
            if trimmed_len < out.len() && out[..trimmed_len].ends_with('\n') {
                let trailing_ws = out[trimmed_len..].to_string();
                out.truncate(trimmed_len);
                out.push_str(&insertions);
                out.push_str(&trailing_ws);
                return Some(out);
            }
            out.push_str(nl);
        }
        out.push_str(&insertions);
    }
    Some(out)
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

/// Returns the effective (`.NET` `<clear>`/`<remove>`/`<add>` order, comment/CDATA-ignoring)
/// value for `key` inside `<appSettings>`.
fn config_value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let source = text.trim_start_matches('\u{feff}');
    let ElementSpan::Block {
        body_start,
        close_start,
    } = find_element_span(source, "appSettings").ok()??
    else {
        return None;
    };
    let body = &source[body_start..close_start];
    let mut found = None;
    for elem in scan_settings_items(body)? {
        match elem.kind {
            SettingsItemKind::Clear => found = None,
            SettingsItemKind::Remove if elem.key == Some(key) => found = None,
            SettingsItemKind::Add if elem.key == Some(key) => found = elem.value,
            _ => {}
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
    fn repair_requires_a_backup_if_a_broken_setting_would_swallow_authentication() {
        let auth = "<add key='authenticationEnabled' value='True'></add>";
        for broken in [
            "<add key='listenerPort' value='8000'>",
            "<add key='listenerPort' value='8000'",
            "<add key='listenerPort' value='8000'/> <remove key='listenerPort'>",
        ] {
            let xml = format!("<configuration><appSettings>{broken}{auth}</appSettings></configuration>");
            assert!(merge_existing_lhm_config(&xml, 8085).is_none());
        }
        let truncated = format!("<configuration><appSettings>{auth}</configuration>");
        assert!(merge_existing_lhm_config(&truncated, 8085).is_none());
        let valid = format!("<configuration><appSettings><add key='listenerPort' value='8000'><!-- keep --></add>{auth}</appSettings></configuration>");
        let merged = merge_existing_lhm_config(&valid, 8085).unwrap();
        assert!(merged.contains(auth));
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

    #[test]
    fn inserts_app_settings_before_closing_configuration_when_absent() {
        let existing = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<configuration>\r\n  <startup><supportedRuntime version=\"v4.0\" /></startup>\r\n</configuration >\r\n";
        let xml = merge_lhm_config(Some(existing), 8085);
        assert!(xml.contains("<startup><supportedRuntime version=\"v4.0\" /></startup>"));
        assert!(xml.contains("<appSettings>\r\n"));
        assert!(lhm_config_is_managed(&xml, 8085));
        let app_pos = xml.find("<appSettings>").unwrap();
        let close_cfg = xml.find("</configuration").unwrap();
        assert!(app_pos < close_cfg);

        // Self-closing <configuration /> is also expanded without losing the prolog.
        let self_closing = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<configuration />";
        let expanded = merge_lhm_config(Some(self_closing), 8085);
        assert!(lhm_config_is_managed(&expanded, 8085));
        assert!(expanded.contains("</configuration>"));
    }

    #[test]
    fn removes_managed_remove_tags_and_places_managed_keys_after_clear() {
        let existing = "<configuration>\n  <appSettings >\n    <add key=\"listenerIp\" value=\"0.0.0.0\" />\n    <add key=\"earlyCustom\" value=\"1\" />\n    <clear />\n    <add key=\"afterClearCustom\" value=\"2\" />\n    <remove key=\"earlyCustom\" />\n    <remove key=\"listenerIp\" />\n    <remove key=\"runWebServerMenuItem\" ></remove >\n  </appSettings >\n</configuration>\n";
        assert!(!lhm_config_is_managed(existing, 8085));
        let xml = merge_lhm_config(Some(existing), 8085);
        assert!(lhm_config_is_managed(&xml, 8085));
        assert!(xml.contains("<add key=\"earlyCustom\" value=\"1\" />"));
        assert!(xml.contains("<add key=\"afterClearCustom\" value=\"2\" />"));
        assert!(xml.contains("<remove key=\"earlyCustom\" />"));
        assert!(!xml.contains("<remove key=\"listenerIp\""));
        assert!(!xml.contains("<remove key=\"runWebServerMenuItem\""));
        let clear_pos = xml.find("<clear />").unwrap();
        let ip_pos = xml.find("key=\"listenerIp\"").unwrap();
        assert!(ip_pos > clear_pos, "managed keys must sit after <clear />: {xml}");
    }

    #[test]
    fn skips_cdata_and_accepts_whitespace_before_closing_angle_bracket() {
        let existing = "<configuration>\n  <appSettings>\n    <![CDATA[<add key=\"listenerIp\" value=\"0.0.0.0\" />]]>\n    <add key=\"listenerIp\" value=\"0.0.0.0\" >content</add  >\n    <add key=\"theme\" value=\"dark\" />\n  </appSettings \n>\n</configuration >\n";
        let xml = merge_lhm_config(Some(existing), 8085);
        assert!(xml.contains("<![CDATA[<add key=\"listenerIp\" value=\"0.0.0.0\" />]]>"));
        assert!(xml.contains("<add key=\"theme\" value=\"dark\" />"));
        assert!(lhm_config_is_managed(&xml, 8085));
        assert_eq!(config_value(&xml, "listenerIp"), Some("127.0.0.1"));
    }

    #[test]
    fn decodes_utf8_utf16le_and_utf16be_configs_and_rejects_corrupt_bytes() {
        let sample = "<?xml version=\"1.0\"?><configuration><appSettings /></configuration>";
        assert_eq!(decode_config_bytes(sample.as_bytes()).unwrap(), sample);

        let mut utf8_bom = vec![0xEF, 0xBB, 0xBF];
        utf8_bom.extend_from_slice(sample.as_bytes());
        assert_eq!(decode_config_bytes(&utf8_bom).unwrap(), sample);

        let mut utf16le = vec![0xFF, 0xFE];
        for u in sample.encode_utf16() {
            utf16le.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(decode_config_bytes(&utf16le).unwrap(), sample);

        let mut utf16be = vec![0xFE, 0xFF];
        for u in sample.encode_utf16() {
            utf16be.extend_from_slice(&u.to_be_bytes());
        }
        assert_eq!(decode_config_bytes(&utf16be).unwrap(), sample);

        // Odd-length UTF-16LE and invalid UTF-8 are rejected cleanly.
        assert!(decode_config_bytes(&[0xFF, 0xFE, 0x3C]).is_err());
        assert!(decode_config_bytes(&[0x80, 0xFF, 0xFE]).is_err());
    }
}
