//! Read Lightroom Classic's table literals without executing Lua.

use serde_json::Value;

use super::{Field, Imported, from_lightroom_fields};

pub(crate) enum LegacyPreset {
    Develop(Imported),
    Metadata { name: String, values: crate::photo_metadata::Values, ignored: Vec<String> },
}

pub(crate) fn read(text: &str, fallback: &str) -> Result<LegacyPreset, String> {
    let start = text.find('{').ok_or("It isn't a Lightroom template.")?;
    let root = Lua { s: text.as_bytes(), i: start }.value(0)?;
    let name = root
        .get("title")
        .and_then(Value::as_str)
        .map(clean_name)
        .filter(|name| !name.is_empty())
        .unwrap_or(fallback);
    match root.get("type").and_then(Value::as_str) {
        Some("Metadata") => return metadata(&root["value"], name),
        Some("Develop") => {}
        _ => return Err("This Lightroom template isn't a Develop or Metadata preset.".into()),
    }
    let controls = root
        .pointer("/value/settings")
        .and_then(Value::as_object)
        .ok_or("The Develop template has no settings.")?;
    let mut fields: Vec<_> = controls
        .iter()
        .map(|(name, value)| {
            let field = match value {
                Value::String(text) => Field::Text(text.clone()),
                Value::Bool(on) => Field::Text(if *on { "True" } else { "False" }.into()),
                Value::Number(number) => Field::Text(number.to_string()),
                Value::Array(values) if name.starts_with("ToneCurve") => Field::List(
                    values
                        .chunks_exact(2)
                        .filter_map(|pair| {
                            Some(format!("{}, {}", pair[0].as_f64()?, pair[1].as_f64()?))
                        })
                        .collect(),
                ),
                _ => Field::Struct,
            };
            (name.clone(), field)
        })
        .collect();
    fields.push(("Name".into(), Field::Text(name.into())));
    let imported = from_lightroom_fields(&fields, fallback)?;
    if imported.preset.is_empty() {
        return Err(format!(
            "No supported settings in this template. {}",
            imported.ignored.join(", ")
        ));
    }
    Ok(LegacyPreset::Develop(imported))
}

fn clean_name(text: &str) -> &str {
    text.strip_prefix("$$$")
        .and_then(|text| text.split_once('='))
        .map_or(text, |(_, label)| label)
        .trim()
}

fn metadata(value: &Value, name: &str) -> Result<LegacyPreset, String> {
    use crate::photo_metadata::{Field as Iptc, Values};

    let mut values = Values::default();
    let mut ignored = Vec::new();
    for (key, value) in value.as_object().ok_or("The metadata template is empty.")? {
        let field = match key.as_str() {
            "title" => Iptc::Title,
            "caption" => Iptc::Caption,
            "headline" => Iptc::Headline,
            "creator" => Iptc::Creator,
            "copyright" => Iptc::Copyright,
            "rightsUsageTerms" => Iptc::RightsTerms,
            "creatorEmail" => Iptc::Email,
            "creatorUrl" => Iptc::Website,
            "creatorPhone" => Iptc::Phone,
            "location" => Iptc::Sublocation,
            "city" => Iptc::City,
            "state" => Iptc::Region,
            "country" => Iptc::Country,
            "isoCountryCode" => Iptc::CountryCode,
            "uuid" => continue,
            _ => {
                if !value.is_null() && value.as_str() != Some("") {
                    ignored.push(key.to_owned());
                }
                continue;
            }
        };
        if let Some(text) = value.as_str() {
            values.insert(field, field.normalize(clean_name(text)));
        } else if !value.is_null() {
            ignored.push(key.to_owned());
        }
    }
    if values.is_empty() {
        return Err(format!("No supported metadata fields. {}", ignored.join(", ")));
    }
    Ok(LegacyPreset::Metadata { name: name.into(), values, ignored })
}

/// Just enough Lua to read a template's table literal.
struct Lua<'a> {
    s: &'a [u8],
    i: usize,
}

impl Lua<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn skip_ws(&mut self) {
        loop {
            while self.peek().is_some_and(|c| c.is_ascii_whitespace()) {
                self.i += 1;
            }
            if self.s[self.i..].starts_with(b"--") {
                if self.s[self.i + 2..].starts_with(b"[[") {
                    match find(self.s, self.i + 4, b"]]") {
                        Some(end) => self.i = end + 2,
                        None => self.i = self.s.len(),
                    }
                } else {
                    while self.peek().is_some_and(|c| c != b'\n') {
                        self.i += 1;
                    }
                }
                continue;
            }
            break;
        }
    }

    fn value(&mut self, depth: usize) -> Result<serde_json::Value, String> {
        if depth > 64 {
            return Err("template nested too deeply".to_string());
        }
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.table(depth),
            Some(b'"') | Some(b'\'') => Ok(serde_json::Value::String(self.string()?)),
            Some(b'[') if self.s[self.i..].starts_with(b"[[") => {
                let end = find(self.s, self.i + 2, b"]]").ok_or("unterminated long string")?;
                let v = String::from_utf8_lossy(&self.s[self.i + 2..end]).into_owned();
                self.i = end + 2;
                Ok(serde_json::Value::String(v))
            }
            Some(c) if c == b'-' || c == b'+' || c == b'.' || c.is_ascii_digit() => {
                let start = self.i;
                self.i += 1;
                while self
                    .peek()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'+'))
                {
                    self.i += 1;
                }
                let t = String::from_utf8_lossy(&self.s[start..self.i]).into_owned();
                let n: f64 =
                    t.trim_start_matches('+').parse().map_err(|_| format!("bad number {t}"))?;
                Ok(serde_json::Number::from_f64(n)
                    .map(serde_json::Value::Number)
                    .unwrap_or(serde_json::Value::Null))
            }
            Some(_) => {
                let word = self.ident();
                match word.as_str() {
                    "true" => Ok(serde_json::Value::Bool(true)),
                    "false" => Ok(serde_json::Value::Bool(false)),
                    "nil" => Ok(serde_json::Value::Null),
                    "" => Err(format!("unexpected character at byte {}", self.i)),
                    // Function calls such as LOC "…": keep the argument.
                    _ => {
                        self.skip_ws();
                        match self.peek() {
                            Some(b'"') | Some(b'\'') | Some(b'{') => self.value(depth + 1),
                            _ => Ok(serde_json::Value::Null),
                        }
                    }
                }
            }
            None => Err("template ended early".to_string()),
        }
    }

    fn ident(&mut self) -> String {
        let start = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_') {
            self.i += 1;
        }
        String::from_utf8_lossy(&self.s[start..self.i]).into_owned()
    }

    fn string(&mut self) -> Result<String, String> {
        let quote = self.peek().ok_or("expected a string")?;
        self.i += 1;
        let mut out = Vec::new();
        while let Some(c) = self.peek() {
            self.i += 1;
            if c == quote {
                return Ok(String::from_utf8_lossy(&out).into_owned());
            }
            if c == b'\\' {
                let Some(e) = self.peek() else { break };
                self.i += 1;
                match e {
                    b'n' => out.push(b'\n'),
                    b't' => out.push(b'\t'),
                    b'r' => out.push(b'\r'),
                    d if d.is_ascii_digit() => {
                        let mut n = (d - b'0') as u32;
                        for _ in 0..2 {
                            match self.peek() {
                                Some(x) if x.is_ascii_digit() => {
                                    n = n * 10 + (x - b'0') as u32;
                                    self.i += 1;
                                }
                                _ => break,
                            }
                        }
                        out.push(n.min(255) as u8);
                    }
                    other => out.push(other),
                }
            } else {
                out.push(c);
            }
        }
        Err("unterminated string".to_string())
    }

    fn table(&mut self, depth: usize) -> Result<serde_json::Value, String> {
        self.i += 1; // '{'
        let mut map = serde_json::Map::new();
        let mut list = Vec::new();
        loop {
            self.skip_ws();
            match self.peek() {
                None => return Err("unterminated table".to_string()),
                Some(b'}') => {
                    self.i += 1;
                    break;
                }
                Some(b',') | Some(b';') => {
                    self.i += 1;
                    continue;
                }
                _ => {}
            }
            // key = value | ["key"] = value | value
            let save = self.i;
            let key = if self.peek() == Some(b'[') && !self.s[self.i..].starts_with(b"[[") {
                self.i += 1;
                let k = match self.value(depth + 1)? {
                    serde_json::Value::String(s) => s,
                    other => other.to_string(),
                };
                self.skip_ws();
                if self.peek() != Some(b']') {
                    return Err("expected ]".to_string());
                }
                self.i += 1;
                Some(k)
            } else if self.peek().is_some_and(|c| c.is_ascii_alphabetic() || c == b'_') {
                let word = self.ident();
                self.skip_ws();
                if self.peek() == Some(b'=') && self.s.get(self.i + 1) != Some(&b'=') {
                    Some(word)
                } else {
                    self.i = save;
                    None
                }
            } else {
                None
            };
            match key {
                Some(k) => {
                    self.skip_ws();
                    if self.peek() != Some(b'=') {
                        return Err("expected =".to_string());
                    }
                    self.i += 1;
                    let v = self.value(depth + 1)?;
                    map.insert(k, v);
                }
                None => list.push(self.value(depth + 1)?),
            }
        }
        if map.is_empty() && !list.is_empty() {
            Ok(serde_json::Value::Array(list))
        } else {
            for (n, v) in list.into_iter().enumerate() {
                map.insert((n + 1).to_string(), v);
            }
            Ok(serde_json::Value::Object(map))
        }
    }
}

fn find(hay: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    hay.get(from..)?.windows(needle.len()).position(|w| w == needle).map(|p| p + from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_sparse_develop_settings_from_legacy_templates() {
        let LegacyPreset::Develop(imported) = read(
            r#"s = {title = "Evening", type = "Develop",
              value = {settings = { Exposure2012 = 0.75, Contrast2012 = -8 }}}"#,
            "Fallback",
        )
        .unwrap() else {
            panic!("expected a Develop preset")
        };
        let preset = imported.preset;
        assert_eq!(preset.name, "Evening");
        assert!(preset.values.contains(&(crate::imaging::Param::Exposure, 0.75)));
        assert!(read("s = { type = 'Develop', value = dofile('other') }", "Test").is_err());
    }
}

#[cfg(test)]
#[test]
fn imports_legacy_metadata_fields_and_reports_unmapped_fields() {
    let LegacyPreset::Metadata { name, values, ignored } = read(
        r#"s = {title = "Studio", type = "Metadata", value = {title = "Photo", creatorEmail = "studio@example.org", keywords = "old"}}"#,
        "Fallback",
    ).unwrap() else { panic!("expected a Metadata preset") };
    assert_eq!(name, "Studio");
    assert_eq!(values.get(crate::photo_metadata::Field::Title), Some("Photo"));
    assert_eq!(values.get(crate::photo_metadata::Field::Email), Some("studio@example.org"));
    assert_eq!(ignored, ["keywords"]);
}
