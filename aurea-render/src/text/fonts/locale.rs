//! The user's UI languages, to pick a face's names in them. Windows language ids (LCIDs) are what
//! the `name` table files its strings by.

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use aurea_font::table::name::{Name, NameId};
use aurea_foundation::sync::LazyLock;

/// The English primary language.
const ENGLISH: u16 = 0x09;

/// The strings for `id` that are in a language but English, with their language ids.
pub(super) fn non_english(table: &Name, id: NameId) -> Vec<(u16, String)> {
    table
        .strings(id)
        .filter_map(|name| Some((name.windows_language()?, name.to_string())))
        .filter(|(language, name)| language & 0x3ff != ENGLISH && !name.is_empty())
        .collect()
}

/// The string in the first wanted language it has: an exact id, else the same primary language.
/// Nothing once English comes first: the English name is the face's own.
pub(super) fn pick<'a>(wanted: &[u16], names: &'a [(u16, String)]) -> Option<&'a str> {
    let wanted = wanted.iter().take_while(|&&want| want & 0x3ff != ENGLISH);
    wanted.into_iter().find_map(|&want| {
        let exact = names.iter().find(|(language, _)| *language == want);
        let primary = || {
            names
                .iter()
                .find(|(language, _)| language & 0x3ff == want & 0x3ff)
        };
        exact.or_else(primary).map(|(_, name)| name.as_str())
    })
}

/// The UI languages as language ids, most preferred first. Empty when the system does not say.
pub(super) fn wanted() -> &'static [u16] {
    static WANTED: LazyLock<Vec<u16>> = LazyLock::new(system);
    &WANTED
}

/// The language id of a BCP 47 or POSIX tag such as `ko-KR` or `zh_TW.UTF-8`.
#[cfg(any(all(unix, not(target_os = "android"), not(target_os = "ios")), test))]
pub(super) fn id_of(tag: &str) -> Option<u16> {
    let tag = tag.split(['.', '@']).next()?.to_ascii_lowercase();
    let mut parts = tag.split(['-', '_']);
    let primary: u16 = match parts.next()? {
        "ar" => 0x01,
        "bg" => 0x02,
        "cs" => 0x05,
        "da" => 0x06,
        "de" => 0x07,
        "el" => 0x08,
        "en" => ENGLISH,
        "es" => 0x0a,
        "fi" => 0x0b,
        "fr" => 0x0c,
        "he" => 0x0d,
        "hu" => 0x0e,
        "it" => 0x10,
        "ja" => 0x11,
        "ko" => 0x12,
        "nl" => 0x13,
        "nb" | "nn" | "no" => 0x14,
        "pl" => 0x15,
        "pt" => 0x16,
        "ro" => 0x18,
        "ru" => 0x19,
        "sk" => 0x1b,
        "sv" => 0x1d,
        "th" => 0x1e,
        "tr" => 0x1f,
        "id" => 0x21,
        "uk" => 0x22,
        "vi" => 0x2a,
        "hi" => 0x39,
        "zh" => 0x04,
        _ => return None,
    };
    if primary == 0x04 {
        // Simplified, Traditional, Hong Kong and Macau Chinese have ids of their own.
        for part in parts {
            match part {
                "cn" | "sg" | "hans" => return Some(if part == "sg" { 0x1004 } else { 0x804 }),
                "tw" | "hant" => return Some(0x404),
                "hk" => return Some(0xc04),
                "mo" => return Some(0x1404),
                _ => {}
            }
        }
        return Some(0x804);
    }
    // The first region of a language is its plain id: 0x412 for Korean.
    Some(primary | 0x400)
}

#[cfg(windows)]
fn system() -> Vec<u16> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetUserDefaultUILanguage() -> u16;
    }
    // SAFETY: takes no arguments and reads no memory of ours.
    let language = unsafe { GetUserDefaultUILanguage() };
    if language == 0 {
        Vec::new()
    } else {
        alloc::vec![language]
    }
}

#[cfg(all(unix, not(target_os = "android"), not(target_os = "ios")))]
fn system() -> Vec<u16> {
    use std::env::var;
    let set = |name: &str| var(name).ok().filter(|value| !value.is_empty());
    let mut tags: Vec<String> = Vec::new();
    if let Some(list) = set("LANGUAGE") {
        tags.extend(list.split(':').map(str::to_owned));
    }
    tags.extend(
        ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .filter_map(|name| set(name)),
    );
    let mut ids: Vec<u16> = tags.iter().filter_map(|tag| id_of(tag)).collect();
    ids.dedup();
    ids
}

#[cfg(not(any(windows, all(unix, not(target_os = "android"), not(target_os = "ios")))))]
fn system() -> Vec<u16> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::{id_of, pick};

    fn names(list: &[(u16, &str)]) -> Vec<(u16, String)> {
        list.iter()
            .map(|&(id, name)| (id, name.to_owned()))
            .collect()
    }

    #[test]
    fn a_wanted_language_beats_the_next_and_the_same_primary_stands_in() {
        let names = names(&[(0x411, "游明朝"), (0x412, "함초롬바탕")]);
        assert_eq!(pick(&[0x412, 0x411], &names), Some("함초롬바탕"));
        assert_eq!(pick(&[0x411, 0x412], &names), Some("游明朝"));
        let names = self::names(&[(0x412, "맑은 고딕")]);
        assert_eq!(pick(&[0x1412], &names), Some("맑은 고딕"));
    }

    #[test]
    fn no_wanted_language_gives_nothing() {
        let names = names(&[(0x412, "바탕")]);
        assert_eq!(pick(&[0x409, 0x407], &names), None);
        assert_eq!(pick(&[], &names), None);
    }

    #[test]
    fn tags_make_language_ids() {
        assert_eq!(id_of("ko-KR"), Some(0x412));
        assert_eq!(id_of("ko_KR.UTF-8"), Some(0x412));
        assert_eq!(id_of("zh-TW"), Some(0x404));
        assert_eq!(id_of("zh_Hans_CN"), Some(0x804));
        assert_eq!(id_of("C"), None);
    }
}
