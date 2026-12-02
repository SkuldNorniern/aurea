use std::env::var;
use std::sync::OnceLock;

use log::{LevelFilter, Log, Metadata, Record, SetLoggerError, set_logger, set_max_level};

/// What gets logged: a level for everything, and levels for targets that override it.
#[derive(Debug, PartialEq)]
struct Filter {
    default: LevelFilter,
    /// `(target, level)`, a target counting for itself and the modules under it.
    targets: Vec<(String, LevelFilter)>,
}

impl Filter {
    fn level(&self, target: &str) -> LevelFilter {
        let under = |prefix: &str| {
            target == prefix
                || target
                    .strip_prefix(prefix)
                    .is_some_and(|rest| rest.starts_with("::"))
        };
        // the longest matching target wins, as in env_logger
        self.targets
            .iter()
            .filter(|(prefix, _)| under(prefix))
            .max_by_key(|(prefix, _)| prefix.len())
            .map_or(self.default, |&(_, level)| level)
    }

    fn max(&self) -> LevelFilter {
        self.targets
            .iter()
            .map(|&(_, level)| level)
            .fold(self.default, Ord::max)
    }
}

struct SimpleLogger;

static FILTER: OnceLock<Filter> = OnceLock::new();

impl Log for SimpleLogger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        FILTER
            .get()
            .is_some_and(|filter| metadata.level() <= filter.level(metadata.target()))
    }

    fn log(&self, record: &Record) {
        if self.enabled(record.metadata()) {
            eprintln!(
                "[{}] {} -- {}",
                record.level(),
                record.target(),
                record.args()
            );
        }
    }

    fn flush(&self) {}
}

static LOGGER: SimpleLogger = SimpleLogger;

/// Logs to stderr at `level` and up. Errors when a logger is set already.
pub fn init(level: LevelFilter) -> Result<(), SetLoggerError> {
    init_with(Filter {
        default: level,
        targets: Vec::new(),
    })
}

/// Logs to stderr as `RUST_LOG` says: comma-separated parts, each a level (`debug`), a target at
/// a level (`aurea=debug`), or a bare target, which logs everything from it. A target covers the
/// modules under it. Unset means `warn`; parts that don't parse are skipped.
pub fn init_from_env() -> Result<(), SetLoggerError> {
    init_with(parse(&var("RUST_LOG").unwrap_or_default()))
}

/// Logs to stderr at info and up.
pub fn init_default() -> Result<(), SetLoggerError> {
    init(LevelFilter::Info)
}

fn init_with(filter: Filter) -> Result<(), SetLoggerError> {
    set_logger(&LOGGER)?;
    set_max_level(filter.max());
    let _ = FILTER.set(filter);
    Ok(())
}

fn level(name: &str) -> Option<LevelFilter> {
    match name.to_ascii_lowercase().as_str() {
        "trace" => Some(LevelFilter::Trace),
        "debug" => Some(LevelFilter::Debug),
        "info" => Some(LevelFilter::Info),
        "warn" => Some(LevelFilter::Warn),
        "error" => Some(LevelFilter::Error),
        "off" => Some(LevelFilter::Off),
        _ => None,
    }
}

fn parse(spec: &str) -> Filter {
    let mut filter = Filter {
        default: LevelFilter::Warn,
        targets: Vec::new(),
    };
    for part in spec.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        match part.split_once('=') {
            Some((target, name)) => {
                if let Some(level) = level(name.trim()) {
                    filter.targets.push((target.trim().to_string(), level));
                }
            }
            None => match level(part) {
                Some(level) => filter.default = level,
                None => filter.targets.push((part.to_string(), LevelFilter::Trace)),
            },
        }
    }
    filter
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bare_level_sets_everything() {
        let filter = parse("debug");
        assert_eq!(filter.level("aurea"), LevelFilter::Debug);
        // documented: unset means warn, and parts that don't parse are skipped
        assert_eq!(parse("").level("aurea"), LevelFilter::Warn);
        assert_eq!(parse("nonsense=loud").level("aurea"), LevelFilter::Warn);
    }

    #[test]
    fn a_target_covers_its_modules_and_the_longest_wins() {
        let filter = parse("info, aurea=debug, aurea::ui=trace, aurea_render=off");
        assert_eq!(filter.level("aurea"), LevelFilter::Debug);
        assert_eq!(filter.level("aurea::window"), LevelFilter::Debug);
        assert_eq!(filter.level("aurea::ui::frame"), LevelFilter::Trace);
        assert_eq!(filter.level("aurea_render"), LevelFilter::Off);
        assert_eq!(
            filter.level("aureal"),
            LevelFilter::Info,
            "a prefix is not a module"
        );
        assert_eq!(filter.max(), LevelFilter::Trace);
    }

    #[test]
    fn a_bare_target_logs_everything_from_it() {
        let filter = parse("warn,aurea");
        assert_eq!(filter.level("aurea::menu"), LevelFilter::Trace);
        assert_eq!(filter.level("zengpu"), LevelFilter::Warn);
    }
}
