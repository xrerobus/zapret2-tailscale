//! A recipe only references two bundled templates. No command line is persisted.
use super::imported_strategies::{find, ImportedStrategy};
use crate::platform::process::LuaStrategy;

pub fn pair(id: &str) -> Option<(&'static ImportedStrategy, &'static ImportedStrategy)> {
    let (a, b) = id.strip_prefix("duo:")?.split_once(':')?;
    let (yt, ds) = (find(a)?, find(b)?);
    if a == b || !ds.profiles.iter().any(|(s, _)| *s == "discord_voice") {
        return None;
    }
    let youtube = |p: &'static ImportedStrategy| {
        p.profiles
            .iter()
            .find(|(s, _)| *s == "youtube")
            .map(|(_, v)| *v)
    };
    (youtube(yt)? != youtube(ds)?).then_some((yt, ds))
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
