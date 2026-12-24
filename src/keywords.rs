//! Shared keyword definitions, the catalog index, and Lightroom keyword lists.

mod panel;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde_json::{Value, json};

use crate::catalog::{Catalog, PhotoId};

pub(crate) use panel::KeywordPanel;

pub(crate) const SUPPORTED: bool = cfg!(any(target_os = "macos", target_os = "linux"));

#[derive(Clone, Debug, PartialEq)]
struct Definition {
    synonyms: Vec<String>,
    export: bool,
}

impl Default for Definition {
    fn default() -> Self {
        Self {
            synonyms: Vec::new(),
            export: true,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct KeywordBook {
    definitions: BTreeMap<String, Definition>,
    sets: BTreeMap<String, Vec<String>>,
    recent: Vec<String>,
}

pub(crate) fn leaf(path: &str) -> &str {
    path.rsplit('|').next().unwrap_or(path)
}

fn ancestors(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('|')
        .map(move |(index, _)| &path[..index])
        .chain([path])
}

fn is_component(value: &str) -> bool {
    !value.is_empty()
        && !value.chars().any(char::is_control)
        && !value.starts_with(['[', '{'])
        && !value.contains('|')
}

fn path_of(value: &str) -> Option<String> {
    let parts: Vec<_> = value.split('|').map(str::trim).collect();
    (parts.len() <= 32 && parts.iter().all(|part| is_component(part))).then(|| parts.join("|"))
}

fn descendant<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    path.strip_prefix(prefix)
        .filter(|suffix| suffix.is_empty() || suffix.starts_with('|'))
}

pub(crate) fn unique(values: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    values
        .into_iter()
        .filter(|value| seen.insert(value.clone()))
        .collect()
}

fn read_words(value: &Value) -> Vec<String> {
    unique(
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_owned)),
    )
}

impl KeywordBook {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn merge_catalog(&mut self, incoming: &Self) {
        for (path, definition) in &incoming.definitions {
            self.definitions.entry(path.clone()).and_modify(|local| {
                local.synonyms = unique(local.synonyms.drain(..).chain(definition.synonyms.iter().cloned()));
            }).or_insert_with(|| definition.clone());
        }
        for (name, words) in &incoming.sets {
            self.sets.entry(name.clone()).or_insert_with(|| words.clone());
        }
    }

    pub(crate) fn output_words(
        &self, words: &[String], options: crate::metadata_policy::KeywordOptions, publishing: bool,
    ) -> Vec<String> {
        let allowed = |path: &str| {
            !publishing || ancestors(path).all(|part| self.definitions.get(part).is_none_or(|def| def.export))
        };
        let paths = unique(words.iter().filter(|word| allowed(word)).flat_map(|word| {
            let parts: Vec<_> = if options.parents { ancestors(word).collect() } else { vec![word.as_str()] };
            parts.into_iter().map(str::to_owned)
        }));
        if !options.synonyms { return paths; }
        let synonyms: Vec<_> = paths.iter().filter_map(|word| self.definitions.get(word))
            .flat_map(|definition| definition.synonyms.iter().cloned()).collect();
        unique(paths.into_iter().chain(synonyms))
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn sets(&self) -> &BTreeMap<String, Vec<String>> {
        &self.sets
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn replace_sets(&mut self, sets: BTreeMap<String, Vec<String>>) {
        self.sets = sets;
    }

    pub(crate) fn to_json(&self) -> Value {
        let definitions: BTreeMap<_, _> = self
            .definitions
            .iter()
            .map(|(path, def)| {
                (
                    path,
                    json!({ "synonyms": def.synonyms, "export": def.export }),
                )
            })
            .collect();
        json!({ "definitions": definitions, "sets": self.sets, "recent": self.recent })
    }

    pub(crate) fn from_json(stored: &Value) -> Self {
        let definitions = stored["definitions"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(path, def)| {
                Some((
                    path_of(path)?,
                    Definition {
                        synonyms: read_words(&def["synonyms"]),
                        export: def["export"].as_bool().unwrap_or(true),
                    },
                ))
            })
            .collect();
        let sets = stored["sets"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, words)| (name.clone(), read_words(words)))
            .collect();
        Self {
            definitions,
            sets,
            recent: read_words(&stored["recent"]),
        }
    }

    pub(crate) fn apply_undo(&mut self, from: &Self, to: &Self) -> bool {
        // Recent usage advances outside catalog edits and must not block undoing definitions.
        if self.definitions != from.definitions || self.sets != from.sets {
            return false;
        }
        self.definitions = to.definitions.clone();
        self.sets = to.sets.clone();
        if self.recent == from.recent {
            self.recent = to.recent.clone();
        } else {
            self.recent.retain(|path| {
                !from.definitions.contains_key(path) || to.definitions.contains_key(path)
            });
        }
        true
    }

    fn remember(&mut self, words: &[String]) -> bool {
        let previous = self.recent.clone();
        for word in words {
            self.recent.retain(|entry| entry != word);
            self.recent.insert(0, word.clone());
        }
        self.recent.truncate(64);
        previous != self.recent
    }

    fn rename(&mut self, from: &str, to: &str) {
        let renamed = |path: &str| {
            descendant(path, from).map_or_else(|| path.into(), |tail| format!("{to}{tail}"))
        };
        self.definitions = std::mem::take(&mut self.definitions)
            .into_iter()
            .map(|(path, def)| (renamed(&path), def))
            .collect();
        for words in self.sets.values_mut().chain([&mut self.recent]) {
            *words = unique(words.iter().map(|path| renamed(path)));
        }
    }

    fn import_text(&mut self, text: &str) -> Result<usize, String> {
        let mut incoming: BTreeMap<String, Definition> = BTreeMap::new();
        let mut path: Vec<&str> = Vec::new();
        for (line, row) in text.trim_start_matches('\u{feff}').lines().enumerate() {
            if row.trim().is_empty() {
                continue;
            }
            let value = row.trim();
            let depth = row.bytes().take_while(|&b| b == b'\t').count();
            let invalid = || format!("Invalid keyword on line {}.", line + 1);
            if depth > path.len() || depth >= 32 {
                return Err(invalid());
            }
            if let Some(alias) = value
                .strip_prefix('{')
                .and_then(|rest| rest.strip_suffix('}'))
            {
                if depth == 0 || !is_component(alias.trim()) {
                    return Err(invalid());
                }
                let definition = incoming
                    .get_mut(&path[..depth].join("|"))
                    .ok_or_else(invalid)?;
                if !definition
                    .synonyms
                    .iter()
                    .any(|word| word.eq_ignore_ascii_case(alias.trim()))
                {
                    definition.synonyms.push(alias.trim().into());
                }
                continue;
            }
            let (name, export) = value
                .strip_prefix('[')
                .and_then(|rest| rest.strip_suffix(']'))
                .map_or((value, true), |name| (name.trim(), false));
            if !is_component(name) {
                return Err(invalid());
            }
            path.truncate(depth);
            path.push(name);
            incoming
                .entry(path.join("|"))
                .or_insert_with(|| Definition {
                    export,
                    ..Default::default()
                });
        }
        let count = incoming.len();
        for (path, def) in incoming {
            let slot = self.definitions.entry(path).or_default();
            slot.export = def.export;
            slot.synonyms = unique(slot.synonyms.iter().cloned().chain(def.synonyms));
        }
        Ok(count)
    }

    fn export_text(&self, index: &KeywordIndex) -> String {
        fn write(out: &mut String, rows: &[KeywordRow], book: &KeywordBook, depth: usize) {
            let indent = "\t".repeat(depth);
            for row in rows {
                let name = leaf(&row.path);
                if !is_component(name) {
                    continue;
                }
                let definition = book.definitions.get(&row.path);
                if definition.is_some_and(|def| !def.export) {
                    out.push_str(&format!("{indent}[{name}]\n"));
                } else {
                    out.push_str(&format!("{indent}{name}\n"));
                }
                if let Some(def) = definition {
                    for synonym in &def.synonyms {
                        out.push_str(&format!("{indent}\t{{{synonym}}}\n"));
                    }
                }
                write(out, &row.children, book, depth + 1);
            }
        }
        let mut text = String::new();
        write(&mut text, &index.rows(), self, 0);
        text
    }
}

#[derive(Default)]
struct KeywordIndex {
    /// Counts include descendants. Exact postings are used for suggestions.
    counts: BTreeMap<String, usize>,
    postings: HashMap<String, Vec<PhotoId>>,
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn canonical_word(catalog: &Catalog, word: String) -> String {
    KeywordIndex::of(catalog).canonical(word, &catalog.keyword_book)
}

struct KeywordRow {
    path: String,
    count: usize,
    children: Vec<Self>,
}

impl KeywordIndex {
    fn of(catalog: &Catalog) -> Self {
        let mut index = Self::default();
        for path in catalog.keyword_book.definitions.keys() {
            for parent in ancestors(path) {
                index.counts.entry(parent.into()).or_default();
            }
        }
        for photo in catalog.photos() {
            let mut seen = HashSet::new();
            for path in &photo.keywords {
                index
                    .postings
                    .entry(path.clone())
                    .or_default()
                    .push(photo.id);
                seen.extend(ancestors(path));
            }
            for path in seen {
                *index.counts.entry(path.into()).or_default() += 1;
            }
        }
        index
    }

    fn rows(&self) -> Vec<KeywordRow> {
        fn render(
            parent: Option<&str>,
            children: &BTreeMap<Option<&str>, Vec<(&str, usize)>>,
        ) -> Vec<KeywordRow> {
            children
                .get(&parent)
                .into_iter()
                .flatten()
                .map(|&(path, count)| KeywordRow {
                    path: path.into(),
                    count,
                    children: render(Some(path), children),
                })
                .collect()
        }
        let mut children: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for (path, &count) in &self.counts {
            children
                .entry(path.rsplit_once('|').map(|(parent, _)| parent))
                .or_default()
                .push((path.as_str(), count));
        }
        render(None, &children)
    }

    fn canonical(&self, word: String, book: &KeywordBook) -> String {
        let folded = word.to_lowercase();
        if let Some(path) = self
            .counts
            .keys()
            .find(|path| path.to_lowercase() == folded)
        {
            return path.clone();
        }
        let mut synonyms = book.definitions.iter().filter(|(_, def)| {
            def.synonyms
                .iter()
                .any(|alias| alias.to_lowercase() == folded)
        });
        match (synonyms.next(), synonyms.next()) {
            (Some((path, _)), None) => path.clone(),
            _ => path_of(&word).unwrap_or(word),
        }
    }

    fn suggestions(&self, query: &str, active: &[String], catalog: &Catalog) -> Vec<String> {
        let query = query.trim().to_lowercase();
        let book = &catalog.keyword_book;
        let matching_photos: HashSet<_> = active
            .iter()
            .filter_map(|word| self.postings.get(word))
            .flatten()
            .copied()
            .collect();
        let mut ranked = Vec::new();
        for (path, count) in &self.counts {
            if active.contains(path) {
                continue;
            }
            let aliases = book
                .definitions
                .get(path)
                .into_iter()
                .flat_map(|def| &def.synonyms);
            let prefix = leaf(path).to_lowercase().starts_with(&query)
                || path.to_lowercase().starts_with(&query);
            let alias_prefix = aliases
                .into_iter()
                .any(|alias| alias.to_lowercase().starts_with(&query));
            if !prefix && !alias_prefix {
                continue;
            }
            let recent = book
                .recent
                .iter()
                .position(|word| word == path)
                .map_or(0, |n| book.recent.len() - n);
            let shared = self
                .postings
                .get(path)
                .into_iter()
                .flatten()
                .filter(|id| matching_photos.contains(id))
                .count();
            if query.is_empty() && recent == 0 && shared == 0 {
                continue;
            }
            ranked.push((
                std::cmp::Reverse((prefix, recent > 0, shared, recent, count)),
                path,
            ));
        }
        ranked.sort_unstable();
        ranked
            .into_iter()
            .take(8)
            .map(|(_, path)| path.clone())
            .collect()
    }
}

pub(crate) fn metadata_terms(words: &[String], style: crate::metadata_policy::KeywordStyle) -> Vec<String> {
    unique(words.iter().map(|path| style.term(path)))
}

/// A source may have flat tags alongside Lightroom paths. Replace each represented leaf with
/// its full path while retaining unrelated flat tags.
pub(crate) fn read_metadata_words(flat: Vec<String>, paths: Vec<String>) -> Vec<String> {
    use crate::metadata_policy::KeywordStyle;
    let represented: BTreeSet<_> = paths.iter().flat_map(|path| {
        [KeywordStyle::Leaf, KeywordStyle::Pipe, KeywordStyle::Slash, KeywordStyle::Chevron]
            .map(|style| style.term(path))
    }).collect();
    let words = flat
        .into_iter()
        .filter(|word| !represented.contains(word))
        .collect::<Vec<_>>();
    unique(
        words
            .into_iter()
            .chain(paths)
            .filter(|word| !word.trim().is_empty()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_output_expands_parents_and_synonyms_and_protects_private_keywords() {
        use crate::metadata_policy::{KeywordOptions, KeywordStyle};
        let book = KeywordBook::from_json(&json!({"definitions": {
            "Places|Coast": {"synonyms": ["shore", "seaside"]},
            "Private": {"export": false},
            "Private|Home": {"synonyms": ["house"]}
        }}));
        let options = KeywordOptions { parents: true, synonyms: true, style: KeywordStyle::Slash };
        let words = ["Places|Coast".into(), "Private|Home".into()];
        let published = book.output_words(&words, options, true);
        assert_eq!(published, ["Places", "Places|Coast", "shore", "seaside"]);
        assert_eq!(metadata_terms(&published, options.style), ["Places", "Places/Coast", "shore", "seaside"]);
        let internal = book.output_words(&words, options, false);
        assert!(internal.contains(&"Private|Home".into()) && internal.contains(&"house".into()));
    }

    #[test]
    fn matches_prefix_synonyms_recency_and_co_occurrence() {
        let mut catalog = Catalog::sample();
        catalog
            .keyword_book
            .import_text("Places\n\tIceland\n\t\tJökulsárlón\n\t\t\t{glacier lagoon}\n")
            .unwrap();
        catalog.photo_mut(0).keywords = vec!["landscape".into()];
        catalog.photo_mut(1).keywords = vec!["landscape".into(), "lake".into(), "ice".into()];
        catalog.keyword_book.remember(&["lake".into()]);
        let index = KeywordIndex::of(&catalog);
        let active = &catalog.photo(0).keywords;
        assert_eq!(index.suggestions("lak", active, &catalog)[0], "lake");
        assert_eq!(
            index.suggestions("glacier lag", active, &catalog),
            ["Places|Iceland|Jökulsárlón"]
        );
        assert_eq!(index.suggestions("", active, &catalog)[0], "lake");
        assert!(
            index
                .suggestions("ic", active, &catalog)
                .contains(&"ice".to_owned())
        );
        assert_eq!(
            index.canonical("Glacier Lagoon".into(), &catalog.keyword_book),
            "Places|Iceland|Jökulsárlón"
        );
    }

    #[test]
    fn keyword_text_preserves_unicode_hierarchy_synonyms_and_private_entries() {
        let mut catalog = Catalog::new("Empty", Vec::new(), Vec::new(), 1);
        let original = "Places\n\tIceland\n\t\tJökulsárlón\n\t\t\t{glacier lagoon}\n[Private]\n";
        assert_eq!(
            catalog
                .keyword_book
                .import_text(&format!("\u{feff}{}", original.replace('\n', "\r\n"))),
            Ok(4)
        );
        let index = KeywordIndex::of(&catalog);
        assert_eq!(catalog.keyword_book.export_text(&index), original);
        let before = catalog.keyword_book.clone();
        assert!(
            catalog
                .keyword_book
                .import_text("New\n\t\tSkipped level")
                .is_err()
        );
        assert_eq!(catalog.keyword_book, before);
        assert_eq!(KeywordBook::from_json(&before.to_json()), before);
    }
}
