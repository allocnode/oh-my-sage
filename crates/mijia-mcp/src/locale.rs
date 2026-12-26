//! Resolve once at startup, before serving requests on multiple threads.
use mijia_rules::language::{self, Language};

fn parse(value: &str) -> Option<Language> {
    let tag = value.trim().split(['-', '_', '.', '@', ':']).next()?;
    if tag.eq_ignore_ascii_case("zh") {
        Some(Language::Chinese)
    } else if (2..=3).contains(&tag.len()) && tag.bytes().all(|b| b.is_ascii_alphabetic()) {
        Some(Language::English)
    } else {
        None
    }
}

fn resolve(
    env: impl Fn(&str) -> Option<String>,
    system: impl FnOnce() -> Option<String>,
) -> Language {
    if let Some(value) = env("OH_MY_SAGE_LANG") {
        match value.trim().split(['-', '_', '.', '@']).next() {
            Some(code) if code.eq_ignore_ascii_case("zh") => return Language::Chinese,
            Some(code) if code.eq_ignore_ascii_case("en") => return Language::English,
            _ => {}
        }
    }
    ["LC_ALL", "LC_MESSAGES", "LANGUAGE", "LANG"]
        .into_iter()
        .filter_map(env)
        .find(|value| !value.trim().is_empty())
        .or_else(system)
        .as_deref()
        .and_then(parse)
        .unwrap_or_default()
}

fn system_language() -> Option<String> {
    #[cfg(any(windows, target_os = "macos"))]
    {
        sys_locale::get_locale()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        None
    }
}

pub fn initialize() {
    language::initialize(resolve(|name| std::env::var(name).ok(), system_language));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn override_precedes_system_settings_and_unknown_defaults_to_chinese() {
        use Language::*;
        for (name, expected) in [
            ("zh-CN", Chinese),
            ("zh_Hant_TW.UTF-8", Chinese),
            ("en-US", English),
            ("en_GB.UTF-8", English),
            ("fr:en", English),
            ("C.UTF-8", Chinese),
            ("POSIX", Chinese),
            ("", Chinese),
        ] {
            assert_eq!(resolve(|_| None, || Some(name.into())), expected);
        }
        let env = |key: &str| Some(if key == "OH_MY_SAGE_LANG" { "en" } else { "zh" }.to_string());
        assert_eq!(resolve(env, || None), English);
        let unsupported = |key: &str| (key == "OH_MY_SAGE_LANG").then(|| "fr".to_string());
        assert_eq!(resolve(unsupported, || Some("zh-CN".into())), Chinese);
        let locale = |key: &str| match key {
            "LC_MESSAGES" => Some("zh_CN.UTF-8".to_string()),
            "LANG" => Some("en_US.UTF-8".to_string()),
            _ => None,
        };
        assert_eq!(resolve(locale, || None), Chinese);
        assert_eq!(resolve(|_| None, || None), Chinese);
    }
}
