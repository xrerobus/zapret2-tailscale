//! A recipe only references two bundled templates. No command line is persisted.
use super::imported_strategies::{blob_file, find, is_runtime_blob, ImportedStrategy};
use std::collections::HashSet;
use crate::platform::process::LuaStrategy;

type Profile = (&'static str, &'static [&'static str]);

fn unique_profile(template: &ImportedStrategy, slug: &str) -> Option<&'static [&'static str]> {
    let mut matching = template.profiles.iter().filter(|(s, _)| *s == slug);
    let args = matching.next()?.1;
    (!args.is_empty() && matching.next().is_none()).then_some(args)
}

/// Effective profile order is inherited from the base. Only its YouTube
/// profile is replaced; the same iterator feeds the generator and dedup.
pub(super) fn effective_profiles(
    base: &ImportedStrategy,
    donor: Option<&ImportedStrategy>,
) -> impl Iterator<Item = Profile> + 'static {
    let youtube = donor.and_then(|template| unique_profile(template, "youtube"));
    base.profiles.iter().map(move |&(slug, args)| {
        (slug, if slug == "youtube" { youtube.unwrap_or(args) } else { args })
    })
}

/// Register only the files referenced by the effective profiles. Runtime
/// clone buffers and inline hex patterns never have a file registration.
pub(super) fn required_blobs(
    base: &ImportedStrategy,
    donor: &ImportedStrategy,
) -> Option<Vec<&'static str>> {
    let mut names = Vec::new();
    for (_, args) in effective_profiles(base, Some(donor)) {
        for arg in args.iter().filter(|arg| arg.starts_with("--lua-desync=")) {
            for part in arg.split(':') {
                let Some(name) = ["blob=", "seqovl_pattern=", "fallback="]
                    .iter()
                    .find_map(|prefix| part.strip_prefix(prefix)) else { continue };
                if name.starts_with("0x") || is_runtime_blob(name) {
                    continue;
                }
                blob_file(name)?;
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
    }
    Some(names)
}

fn valid_base(base: &ImportedStrategy) -> bool {
    let mut slugs = HashSet::new();
    base.profiles.iter().all(|(slug, args)| !args.is_empty() && slugs.insert(*slug))
        && unique_profile(base, "discord_voice").is_some()
        && unique_profile(base, "discord_media").is_some()
}

pub fn pair(id: &str) -> Option<(&'static ImportedStrategy, &'static ImportedStrategy)> {
    let (a, b) = id.strip_prefix("duo:")?.split_once(':')?;
    let (yt, ds) = (find(a)?, find(b)?);
    if a == b || !valid_base(ds) || unique_profile(yt, "youtube")? == unique_profile(ds, "youtube")? {
        return None;
    }
    required_blobs(ds, yt)?;
    Some((yt, ds))
}

/// Validation of persisted identifiers deliberately does not canonicalize
/// aliases. New auto-tune candidates may request distinct effective recipes
/// so identical rules from multiple presets do not consume all three slots.
pub fn compatible(ids: Vec<String>, distinct: bool) -> Vec<String> {
    let mut seen_profiles = HashSet::new();
    let mut seen_ids = HashSet::new();
    let mut result = Vec::new();
    for id in ids.into_iter().take(super::imported_strategies::all().len().pow(2)) {
        let Some((yt, ds)) = pair(&id) else { continue };
        if !seen_ids.insert(id.clone()) {
            continue;
        }
        if distinct && !seen_profiles.insert(effective_profiles(ds, Some(yt)).collect::<Vec<_>>()) {
            continue;
        }
        result.push(id);
        if distinct && result.len() == 3 {
            break;
        }
    }
    result
}


pub fn title(id: &str) -> Option<String> {
    let (a, b) = pair(id)?;
    Some(format!(
        "YouTube · {} + Discord · {}",
        a.name.trim_start_matches("zapret2 "),
        b.name.trim_start_matches("zapret2 ")
    ))
}

pub fn include(list: &mut Vec<LuaStrategy>, id: &str) {
    let Some((yt, ds)) = pair(id) else { return };
    if list.iter().any(|s| s.id == id) {
        return;
    }
    let Some(mut item) = list.iter().find(|s| s.id == ds.id).cloned() else {
        return;
    };
    item.id = id.into();
    item.name = title(id).unwrap();
    item.filename = format!("{} + {}", yt.filename, ds.filename);
    item.description = format!("YouTube — {} · Discord — {}", yt.name, ds.name);
    list.push(item);
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::imported_strategies::all;

    #[test]
    fn compatible_preserves_saved_aliases_but_distinct_probes_fill_three_slots() {
        let a = "duo:kinlay0-double-fake:kinlay0-exp1";
        let alias = "duo:kinlay0-single-fake:kinlay0-exp1";
        let b = "duo:kinlay0-exp5:kinlay0-exp1";
        let c = "duo:kinlay0-circular:kinlay0-exp1";
        let input = ["duo:invalid:custom", a, alias, a, b, c]
            .into_iter().map(String::from).collect::<Vec<_>>();
        assert_eq!(compatible(input.clone(), false), [a, alias, b, c]);
        assert_eq!(compatible(input, true), [a, b, c]);
    }

    #[test]
    fn current_pool_has_588_valid_ids_and_338_effective_recipes() {
        let mut valid = 0;
        let mut effective = HashSet::new();
        for yt in all() {
            for ds in all() {
                let id = format!("duo:{}:{}", yt.id, ds.id);
                if let Some((donor, base)) = pair(&id) {
                    assert_eq!(donor.id, yt.id);
                    assert_eq!(base.id, ds.id);
                    valid += 1;
                    effective.insert(effective_profiles(base, Some(donor)).collect::<Vec<_>>());
                }
            }
        }
        // Pin the current vendored collection so accidental pruning or
        // alias collisions are visible when the collection is updated.
        assert_eq!(valid, 588);
        assert_eq!(effective.len(), 338);
    }

    #[test]
    fn malformed_templates_fail_closed() {
        let template = find("kinlay0-exp1").unwrap();
        let dup = ImportedStrategy {
            profiles: &[("youtube", &["--filter-tcp=443"]), ("youtube", &["--filter-tcp=80"]),
                        ("discord_voice", &["--filter-udp=443"]),
                        ("discord_media", &["--filter-tcp=443"])],
            ..*template
        };
        assert!(unique_profile(&dup, "youtube").is_none());
        assert!(!valid_base(&dup));
        let missing = ImportedStrategy {
            profiles: &[("youtube", &["--filter-tcp=443"]), ("discord_voice", &["--filter-udp=443"])],
            ..*template
        };
        assert!(!valid_base(&missing));
        let unknown_blob = ImportedStrategy {
            profiles: &[("youtube", &["--lua-desync=fake:blob=undefined_blob"])],
            ..*template
        };
        assert!(required_blobs(template, &unknown_blob).is_none());
    }
}
