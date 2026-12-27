//! Encrypted subscriptions are handled only by Happ, after an explicit click.
//! Never parse or persist the payload as a sing-box profile.
fn normalized(text: &str) -> Result<String, String> {
    let value = text.trim();
    let payload = value
        .strip_prefix("happ://crypt5/")
        .or_else(|| value.strip_prefix(r"happ\://crypt5/"))
        .ok_or("Ожидается подписка Happ crypt5")?;
    if payload.is_empty()
        || payload.len() > 8192
        || !payload
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+/=_-".contains(&b))
    {
        return Err("Некорректная ссылка Happ".into());
    }
    Ok(format!("happ://crypt5/{payload}"))
}

#[tauri::command]
pub fn vpn_open_happ(text: String) -> Result<(), String> {
    let url = normalized(&text)?;
    tauri_plugin_opener::open_url(url, None::<&str>)
        .map_err(|_| "Не удалось открыть ссылку. Проверьте установку Happ.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_single_happ_link() {
        assert_eq!(
            normalized(r"happ\://crypt5/a+/=b==").unwrap(),
            "happ://crypt5/a+/=b=="
        );
        for bad in [
            "happ://crypt5/",
            "https://example.org",
            "happ://crypt5/a\nx",
            "happ://crypt5/a?b",
            "happ://crypt5/a&b",
        ] {
            assert!(normalized(bad).is_err())
        }
    }
    #[test]
    #[ignore = "explicit local Happ integration test with supplied link"]
    fn external_handoff() {
        let Some(path) = std::env::var_os("ZAPRET_TEST_HAPP_INPUT") else {
            return;
        };
        let text = std::fs::read_to_string(path).unwrap();
        assert!(super::super::import::parse(&text).is_err());
        vpn_open_happ(text).unwrap();
    }
}
