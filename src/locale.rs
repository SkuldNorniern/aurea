//! The languages the user asked the system to show apps in.

use std::sync::Mutex;
use std::sync::PoisonError;
use std::time::{SystemTime, UNIX_EPOCH};

mod zone;

/// A menu row every app has, so its name is the same across them. See [`standard_label`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum StandardLabel {
    /// The File menu.
    File,
    /// The Edit menu.
    Edit,
    /// The View menu.
    View,
    /// The Window menu.
    Window,
    /// The Help menu.
    Help,
    /// A new document.
    New,
    /// Open a document.
    Open,
    /// Save it.
    Save,
    /// Save it elsewhere.
    SaveAs,
    /// Close it.
    Close,
    /// Leave the app.
    Quit,
    /// The app's settings.
    Settings,
    /// Take back the last change.
    Undo,
    /// Do it again.
    Redo,
    /// Move to the clipboard.
    Cut,
    /// Copy to the clipboard.
    Copy,
    /// Bring in from the clipboard.
    Paste,
    /// Remove it.
    Delete,
    /// Select everything.
    SelectAll,
    /// Look closer.
    ZoomIn,
    /// Look further.
    ZoomOut,
    /// One to one.
    ActualSize,
    /// All of it in view.
    FitToScreen,
    /// The whole screen.
    FullScreen,
    /// Down to the dock or taskbar.
    Minimize,
    /// About the app.
    About,
}

/// The name of a standard menu row in `locale`, such as `ko-KR`: English and Korean so far, and
/// English for any other language.
///
/// ```
/// use aurea::locale::{StandardLabel, standard_label};
///
/// assert_eq!(standard_label(StandardLabel::Save, "en-US"), "Save");
/// assert_eq!(standard_label(StandardLabel::Save, "ko_KR"), "저장");
/// assert_eq!(standard_label(StandardLabel::Save, "fr-FR"), "Save");
/// ```
pub fn standard_label(label: StandardLabel, locale: &str) -> &'static str {
    use StandardLabel as L;
    let korean = locale.split(['-', '_']).next() == Some("ko");
    let (english, hangul) = match label {
        L::File => ("File", "파일"),
        L::Edit => ("Edit", "편집"),
        L::View => ("View", "보기"),
        L::Window => ("Window", "창"),
        L::Help => ("Help", "도움말"),
        L::New => ("New", "새로 만들기"),
        L::Open => ("Open", "열기"),
        L::Save => ("Save", "저장"),
        L::SaveAs => ("Save As", "다른 이름으로 저장"),
        L::Close => ("Close", "닫기"),
        L::Quit => ("Quit", "종료"),
        L::Settings => ("Settings", "설정"),
        L::Undo => ("Undo", "실행 취소"),
        L::Redo => ("Redo", "다시 실행"),
        L::Cut => ("Cut", "잘라내기"),
        L::Copy => ("Copy", "복사"),
        L::Paste => ("Paste", "붙여넣기"),
        L::Delete => ("Delete", "삭제"),
        L::SelectAll => ("Select All", "모두 선택"),
        L::ZoomIn => ("Zoom In", "확대"),
        L::ZoomOut => ("Zoom Out", "축소"),
        L::ActualSize => ("Actual Size", "실제 크기"),
        L::FitToScreen => ("Fit to Screen", "화면에 맞춤"),
        L::FullScreen => ("Full Screen", "전체 화면"),
        L::Minimize => ("Minimize", "최소화"),
        L::About => ("About", "정보"),
    };
    if korean { hangul } else { english }
}

/// The languages last seen, to tell a change when the app comes back.
static SEEN: Mutex<Option<Vec<String>>> = Mutex::new(None);

/// Whether the languages differ from when this was last asked; false the first time.
#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
pub(crate) fn changed() -> bool {
    moved_on(
        locales(),
        &mut SEEN.lock().unwrap_or_else(PoisonError::into_inner),
    )
}

fn moved_on(now: Vec<String>, seen: &mut Option<Vec<String>>) -> bool {
    let changed = seen.as_ref().is_some_and(|before| *before != now);
    *seen = Some(now);
    changed
}

/// The user's preferred UI languages, most preferred first, as BCP 47 tags such as `ko-KR`. Empty
/// when the system does not say. On Linux and the BSDs they come from `LC_ALL`, `LC_MESSAGES`,
/// `LANG` and `LANGUAGE`; elsewhere from the system.
pub fn locales() -> Vec<String> {
    #[cfg(all(
        unix,
        not(target_os = "macos"),
        not(target_os = "ios"),
        not(target_os = "android")
    ))]
    {
        use std::env;
        from_env(|name| env::var(name).ok())
    }
    #[cfg(not(all(
        unix,
        not(target_os = "macos"),
        not(target_os = "ios"),
        not(target_os = "android")
    )))]
    {
        from_platform()
    }
}

/// How far local time is ahead of UTC at the moment `at`, in seconds, daylight saving time
/// included: 32400 in Seoul, negative west of Greenwich. `None` when the system does not say.
///
/// ```
/// use std::time::{Duration, SystemTime, UNIX_EPOCH};
///
/// let now = SystemTime::now();
/// let utc = now.duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO).as_secs() as i64;
/// let local = utc + i64::from(aurea::locale::utc_offset(now).unwrap_or(0));
/// println!("{:02}:{:02}", local / 3600 % 24, local / 60 % 60);
/// ```
pub fn utc_offset(at: SystemTime) -> Option<i32> {
    zone::offset(match at.duration_since(UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_secs()).ok()?,
        // rounds down, as after 1970
        Err(e) => {
            let before = e.duration();
            let part = i64::from(before.subsec_nanos() > 0);
            -i64::try_from(before.as_secs()).ok()? - part
        }
    })
}

/// The first of [`locales`], or `None` when there are none.
pub fn locale() -> Option<String> {
    locales().into_iter().next()
}

#[cfg(target_os = "android")]
fn from_platform() -> Vec<String> {
    use crate::android::language_tags;

    language_tags()
}

#[cfg(not(any(
    all(
        unix,
        not(target_os = "macos"),
        not(target_os = "ios"),
        not(target_os = "android")
    ),
    target_os = "android"
)))]
fn from_platform() -> Vec<String> {
    use std::os::raw::c_char;
    use std::str;

    use crate::ffi::ng_platform_locales;

    let mut buf = vec![0u8; 128];
    loop {
        let cap = i32::try_from(buf.len()).unwrap_or(i32::MAX);
        let need = unsafe { ng_platform_locales(buf.as_mut_ptr().cast::<c_char>(), cap) };
        let Ok(need) = usize::try_from(need) else {
            return Vec::new();
        };
        if need == 0 {
            return Vec::new();
        }
        if need <= buf.len() {
            buf.truncate(need);
            break;
        }
        buf.resize(need, 0);
    }
    buf.split(|&b| b == 0)
        .filter_map(|tag| str::from_utf8(tag).ok())
        .filter_map(normalize)
        .collect()
}

#[cfg_attr(
    not(all(
        unix,
        not(target_os = "macos"),
        not(target_os = "ios"),
        not(target_os = "android")
    )),
    allow(dead_code)
)]
fn from_env(var: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let set = |name: &str| var(name).filter(|v| !v.is_empty());
    let Some(current) = set("LC_ALL")
        .or_else(|| set("LC_MESSAGES"))
        .or_else(|| set("LANG"))
    else {
        return Vec::new();
    };
    let current = normalize(&current);
    let mut tags = Vec::new();
    if current.is_some()
        && let Some(list) = set("LANGUAGE")
    {
        tags.extend(list.split(':').filter_map(normalize));
    }
    tags.extend(current);
    let mut seen = Vec::with_capacity(tags.len());
    tags.retain(|tag| {
        let new = !seen.contains(tag);
        if new {
            seen.push(tag.clone());
        }
        new
    });
    tags
}

fn normalize(tag: &str) -> Option<String> {
    let tag = tag.split(['.', '@']).next().unwrap_or("").trim();
    if tag.is_empty() || tag == "C" || tag == "POSIX" {
        return None;
    }
    Some(tag.replace('_', "-"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_change_shows_once_and_not_the_first_time() {
        let mut seen = None;
        assert!(!moved_on(vec!["en".into()], &mut seen));
        assert!(!moved_on(vec!["en".into()], &mut seen));
        assert!(moved_on(vec!["ko".into()], &mut seen));
        assert!(!moved_on(vec!["ko".into()], &mut seen));
    }

    #[test]
    fn the_offset_is_a_real_zones_on_both_sides_of_1970() {
        let day = Duration::from_secs(86_400);
        for at in [UNIX_EPOCH + day * 20_000, UNIX_EPOCH - day * 500] {
            let offset = utc_offset(at).expect("offset");
            assert!((-12 * 3600..=14 * 3600).contains(&offset), "{offset}");
        }
    }

    #[test]
    fn standard_labels_follow_the_language_not_the_region() {
        let label = |tag| standard_label(StandardLabel::FitToScreen, tag);
        assert_eq!(label("ko-KR"), label("ko"));
        assert_ne!(label("ko-KR"), label("en-US"));
        assert_eq!(label("kok-IN"), label("en-US"), "not Korean");
    }

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| (*v).to_string())
        }
    }

    #[test]
    fn posix_names_become_bcp47_tags() {
        assert_eq!(normalize("ko_KR.UTF-8").as_deref(), Some("ko-KR"));
        assert_eq!(normalize("de_DE@euro").as_deref(), Some("de-DE"));
        assert_eq!(normalize("ja").as_deref(), Some("ja"));
        assert_eq!(normalize("zh-Hans-CN").as_deref(), Some("zh-Hans-CN"));
        assert_eq!(normalize("C.UTF-8"), None);
        assert_eq!(normalize("POSIX"), None);
        assert_eq!(normalize(""), None);
    }

    #[test]
    fn language_list_comes_before_the_locale() {
        let tags = from_env(env(&[("LANGUAGE", "ja:en_GB"), ("LANG", "ko_KR.UTF-8")]));
        assert_eq!(tags, ["ja", "en-GB", "ko-KR"]);
    }

    #[test]
    fn lc_all_wins_over_lang() {
        let tags = from_env(env(&[("LC_ALL", "fr_FR.UTF-8"), ("LANG", "ko_KR.UTF-8")]));
        assert_eq!(tags, ["fr-FR"]);
    }

    #[test]
    fn c_locale_ignores_language_as_gettext_does() {
        assert!(from_env(env(&[("LANGUAGE", "ja"), ("LANG", "C")])).is_empty());
    }

    #[test]
    fn repeats_are_listed_once() {
        let tags = from_env(env(&[("LANGUAGE", "ko_KR:en"), ("LANG", "ko_KR.UTF-8")]));
        assert_eq!(tags, ["ko-KR", "en"]);
    }
}
