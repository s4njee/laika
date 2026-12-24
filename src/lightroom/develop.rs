//! Lightroom serializes its current Develop settings as data in a Lua table.

use crate::imaging::{DEFAULT_WHITE, Settings};
use crate::metadata::{CRS_CONSTRAIN, from_lightroom_crop};
use crate::presets::{Field, from_lightroom_fields};
use std::collections::BTreeSet;

pub(super) const MAX_BYTES: usize = 2 * 1024 * 1024;

pub(super) fn read(text: &str, as_shot: Option<(f32, f32)>, aspect: f32, is_raw: bool, omitted: &mut BTreeSet<String>) -> Option<Settings> {
    let mut fields = Lua(text).fields()?;
    let mut settings = Settings::default();
    let field = |name| {
        fields.iter().find_map(|(key, value)| match value {
            Field::Text(text) if key == name => Some(text.as_str()),
            _ => None,
        })
    };
    let number = |name| field(name).and_then(|v| v.parse::<f32>().ok()).filter(|v| v.is_finite());
    let flag = |name| field(name).is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1");
    let constrain = flag(CRS_CONSTRAIN.trim_start_matches("crs:"));
    let crop_keys = ["CropLeft", "CropTop", "CropRight", "CropBottom"];
    let mut crop = settings.crop;
    if flag("HasCrop") || (field("HasCrop").is_none() && crop_keys.iter().any(|k| field(*k).is_some())) {
        let [l, t, r, b] = std::array::from_fn(|i| number(crop_keys[i]).unwrap_or(if i < 2 { 0.0 } else { 1.0 }));
        if r > l && b > t && [l, t, r, b].into_iter().all(|v| (-1.0..=2.0).contains(&v)) {
            let angle = number("CropAngle").unwrap_or(0.0).clamp(-45.0, 45.0);
            crop = from_lightroom_crop(l, t, r, b, angle, aspect);
        }
    }
    // Don't report the settings we import separately from presets as omissions.
    fields.retain(|(name, _)| !crop_keys.contains(&name.as_str()) && !matches!(name.as_str(), "HasCrop" | "CropAngle"));
    if let Ok(import) = from_lightroom_fields(&fields, "Lightroom") {
        omitted.extend(import.ignored);
        settings = import.preset.apply(&settings, as_shot.or(is_raw.then_some(DEFAULT_WHITE)));
    }
    settings.transform.constrain = constrain;
    settings.crop = crop;
    Some(settings)
}

struct Lua<'a>(&'a str);

impl<'a> Lua<'a> {
    fn space(&mut self) {
        loop {
            self.0 = self.0.trim_start();
            let Some(comment) = self.0.strip_prefix("--") else { break };
            self.0 = comment.split_once('\n').map_or("", |(_, rest)| rest);
        }
    }

    fn take(&mut self, prefix: &str) -> bool {
        self.space();
        let Some(rest) = self.0.strip_prefix(prefix) else { return false };
        self.0 = rest;
        true
    }

    fn atom(&mut self) -> Option<&'a str> {
        self.space();
        let end = self
            .0
            .find(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '-' | '+' | '.'))
            .unwrap_or(self.0.len());
        if end == 0 {
            return None;
        }
        let (start, rest) = self.0.split_at(end);
        self.0 = rest;
        Some(start)
    }

    fn string(&mut self) -> Option<String> {
        self.space();
        let quote = self.0.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
        let mut full = String::new();
        let mut chars = self.0[1..].char_indices();
        while let Some((i, c)) = chars.next() {
            match c {
                c if c == quote => {
                    self.0 = &self.0[i + 2..];
                    return Some(full);
                }
                '\\' => {
                    let (_, c) = chars.next()?;
                    full.push(match c {
                        'n' => '\n',
                        'r' => '\r',
                        't' => '\t',
                        _ => c,
                    });
                }
                c => full.push(c),
            }
        }
        None
    }

    /// Skip the contents of an already-open nested table without interpreting it as code.
    fn skip_table(&mut self) -> Option<()> {
        let mut depth = 1usize;
        while depth > 0 {
            self.space();
            match self.0.chars().next()? {
                '"' | '\'' => {
                    self.string()?;
                }
                '{' => {
                    depth += 1;
                    self.0 = &self.0[1..];
                }
                '}' => {
                    depth -= 1;
                    self.0 = &self.0[1..];
                }
                c => self.0 = &self.0[c.len_utf8()..],
            }
        }
        Some(())
    }

    fn curve(&mut self) -> Option<Field> {
        let start = self.0;
        let mut entries = Vec::new();
        while !self.take("}") {
            let Some(value) = self
                .string()
                .or_else(|| self.atom().and_then(|n| n.parse::<f32>().ok().map(|_| n.to_string())))
            else {
                self.0 = start;
                self.skip_table()?;
                return Some(Field::Struct);
            };
            entries.push(value);
            if !self.take(",") && !self.take(";") {
                self.take("}").then_some(())?;
                break;
            }
        }
        if !entries.is_empty() && entries.iter().all(|v| !v.contains(',')) && entries.len() % 2 == 0 {
            entries = entries.chunks_exact(2).map(|xy| format!("{}, {}", xy[0], xy[1])).collect();
        }
        Some(Field::List(entries))
    }

    fn fields(mut self) -> Option<Vec<(String, Field)>> {
        if self.0.len() > MAX_BYTES {
            return None;
        }
        if self.take("s") {
            self.take("=").then_some(())?;
        } else {
            self.take("return");
        }
        self.take("{").then_some(())?;
        let mut fields = Vec::new();
        while !self.take("}") {
            let key = if self.take("[") {
                let key = self.string()?;
                self.take("]").then_some(())?;
                key
            } else {
                self.atom()?.to_string()
            };
            self.take("=").then_some(())?;
            let value = if self.take("{") {
                if key.starts_with("ToneCurve") {
                    self.curve()?
                } else {
                    self.skip_table()?;
                    Field::Struct
                }
            } else {
                Field::Text(self.string().or_else(|| self.atom().map(str::to_string))?)
            };
            fields.push((key, value));
            if !self.take(",") && !self.take(";") {
                self.take("}").then_some(())?;
                break;
            }
        }
        self.take(";");
        self.space();
        self.0.is_empty().then_some(fields)
    }
}
