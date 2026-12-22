//! A dock arrangement as a plain value, to save between runs and load back.

use std::fmt::Write;

use super::tree::DockTree;
use crate::ui::layout::Axis;

const MAX_DEPTH: usize = 64;

/// A dock arrangement: groups of tabs, split side by side or one above the other.
///
/// ```
/// use aurea::ui::DockPlan;
/// let plan = DockPlan::Tabs { panels: vec![1u8, 2], active: 0 };
/// let text = plan.to_text(|p| p.to_string());
/// assert_eq!(DockPlan::from_text(&text, |s| s.parse().ok()), Some(plan));
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum DockPlan<P> {
    /// One group: its panels in tab order, and which shows.
    Tabs {
        /// Panels in tab order.
        panels: Vec<P>,
        /// Index of the shown panel.
        active: usize,
    },
    /// A group folded to a column of icons, written `collapsed(` where [`Tabs`](Self::Tabs) is
    /// `tabs(`. Plan text from before the variant has none and loads open.
    Collapsed {
        /// Panels in tab order.
        panels: Vec<P>,
        /// Index of the panel its flyout shows.
        active: usize,
    },
    /// Two parts sharing the room, `ratio` of it the first's.
    Split {
        /// Direction of the split.
        axis: Axis,
        /// Share of the room given to the first part.
        ratio: f32,
        /// The first part.
        first: Box<DockPlan<P>>,
        /// The second part.
        second: Box<DockPlan<P>>,
    },
}

impl<P: Copy + PartialEq> DockPlan<P> {
    /// The plan as text, each panel written by `name`. A name with `( ) , : "` or `\` in it,
    /// spaces around it or nothing at all is written in quotes, so it reads back the same.
    pub fn to_text(&self, name: impl Fn(P) -> String + Copy) -> String {
        let mut out = String::new();
        self.write(&mut out, name);
        out
    }

    fn write(&self, out: &mut String, name: impl Fn(P) -> String + Copy) {
        match self {
            Self::Tabs { panels, active } | Self::Collapsed { panels, active } => {
                let kind = if matches!(self, Self::Tabs { .. }) {
                    "tabs"
                } else {
                    "collapsed"
                };
                let _ = write!(out, "{kind}({active}:");
                for (i, p) in panels.iter().enumerate() {
                    out.push_str(if i == 0 { " " } else { ", " });
                    push_name(out, &name(*p));
                }
                out.push(')');
            }
            Self::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                let kind = match axis {
                    Axis::Row => "row",
                    Axis::Column => "col",
                };
                let _ = write!(out, "{kind}({ratio}, ");
                first.write(out, name);
                out.push_str(", ");
                second.write(out, name);
                out.push(')');
            }
        }
    }

    /// Reads [`to_text`](Self::to_text)'s output, each name read back by `parse`.
    pub fn from_text(text: &str, parse: impl Fn(&str) -> Option<P> + Copy) -> Option<Self> {
        let mut r = Reader { s: text, i: 0 };
        let plan = r.plan(parse, 0)?;
        r.skip_spaces();
        (r.i == r.s.len()).then_some(plan)
    }
}

/// `name` as is, or quoted with `"` and `\` escaped when [`Reader::word`] would not read it back.
fn push_name(out: &mut String, name: &str) {
    let plain =
        !name.is_empty() && name.trim() == name && !name.contains(['(', ')', ',', ':', '"', '\\']);
    if plain {
        out.push_str(name);
        return;
    }
    out.push('"');
    for c in name.chars() {
        if matches!(c, '"' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
}

struct Reader<'a> {
    s: &'a str,
    i: usize,
}

impl<'a> Reader<'a> {
    fn skip_spaces(&mut self) {
        let rest = &self.s[self.i..];
        self.i += rest.len() - rest.trim_start().len();
    }

    fn eat(&mut self, token: &str) -> Option<()> {
        self.skip_spaces();
        self.s[self.i..]
            .starts_with(token)
            .then(|| self.i += token.len())
    }

    fn word(&mut self) -> Option<&'a str> {
        self.skip_spaces();
        let s: &'a str = self.s;
        let rest = &s[self.i..];
        let end = rest.find(['(', ')', ',', ':']).unwrap_or(rest.len());
        self.i += end;
        let word = rest[..end].trim();
        (!word.is_empty()).then_some(word)
    }

    /// A panel name: a quoted one unescaped, or a plain [`Self::word`].
    fn name(&mut self) -> Option<String> {
        self.skip_spaces();
        let Some(rest) = self.s[self.i..].strip_prefix('"') else {
            return self.word().map(str::to_owned);
        };
        let mut out = String::new();
        let mut chars = rest.char_indices();
        while let Some((at, c)) = chars.next() {
            match c {
                '"' => {
                    self.i += 1 + at + 1;
                    return Some(out);
                }
                '\\' => out.push(chars.next()?.1),
                c => out.push(c),
            }
        }
        None
    }

    fn plan<P>(
        &mut self,
        parse: impl Fn(&str) -> Option<P> + Copy,
        depth: usize,
    ) -> Option<DockPlan<P>> {
        if depth > MAX_DEPTH {
            return None;
        }
        let kind = self.word()?;
        self.eat("(")?;
        let plan = match kind {
            "tabs" => self.tabs(parse)?,
            "collapsed" => match self.tabs(parse)? {
                DockPlan::Tabs { panels, active } => DockPlan::Collapsed { panels, active },
                plan => plan,
            },
            "row" => self.split(Axis::Row, parse, depth)?,
            "col" => self.split(Axis::Column, parse, depth)?,
            _ => return None,
        };
        self.eat(")")?;
        Some(plan)
    }

    fn tabs<P>(&mut self, parse: impl Fn(&str) -> Option<P> + Copy) -> Option<DockPlan<P>> {
        let active = self.word()?.parse().ok()?;
        self.eat(":")?;
        let mut panels = vec![parse(&self.name()?)?];
        while self.eat(",").is_some() {
            panels.push(parse(&self.name()?)?);
        }
        Some(DockPlan::Tabs { panels, active })
    }

    fn split<P>(
        &mut self,
        axis: Axis,
        parse: impl Fn(&str) -> Option<P> + Copy,
        depth: usize,
    ) -> Option<DockPlan<P>> {
        let ratio = self.word()?.parse().ok()?;
        self.eat(",")?;
        let first = Box::new(self.plan(parse, depth + 1)?);
        self.eat(",")?;
        let second = Box::new(self.plan(parse, depth + 1)?);
        Some(DockPlan::Split {
            axis,
            ratio,
            first,
            second,
        })
    }
}

impl<P: Copy + PartialEq> DockTree<P> {
    /// The arrangement as a plain value, `None` for an empty tree.
    pub fn plan(&self) -> Option<DockPlan<P>> {
        self.root_plan()
    }

    /// A tree laid out as `plan`. A panel named twice is kept once, and the ratio is clamped to
    /// 0 to 1.
    pub fn from_plan(plan: &DockPlan<P>) -> Self {
        let mut seen = Vec::new();
        Self::from_root_plan(plan, &mut seen)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::Rect;
    use crate::ui::{DockLayout, DockMetrics, DockSide};

    fn name(p: u8) -> String {
        ["tools", "canvas", "preview", "layers"][usize::from(p)].to_string()
    }

    fn parse(s: &str) -> Option<u8> {
        ["tools", "canvas", "preview", "layers"]
            .iter()
            .position(|n| *n == s)
            .and_then(|i| u8::try_from(i).ok())
    }

    fn editor() -> DockTree<u8> {
        let mut tree = DockTree::new(1);
        tree.insert_sized(0, 1, DockSide::Left, 0.25);
        tree.insert(2, 1, DockSide::Center);
        tree.insert_sized(3, 1, DockSide::Bottom, 0.3);
        tree.activate(2);
        tree
    }

    fn laid_out(tree: &DockTree<u8>) -> DockLayout<u8> {
        let mut out = DockLayout::default();
        let metrics = DockMetrics {
            strip: 24.0,
            gap: 4.0,
            min_part: 40.0,
        };
        tree.layout(Rect::new(0.0, 0.0, 800.0, 600.0), metrics, &mut out);
        out
    }

    #[test]
    fn a_saved_plan_rebuilds_the_same_layout() {
        let tree = editor();
        let plan = tree.plan().expect("plan");
        let text = plan.to_text(name);
        let back = DockPlan::from_text(&text, parse).expect("parses");
        assert_eq!(back, plan, "{text}");
        let rebuilt = DockTree::from_plan(&back);
        assert_eq!(laid_out(&rebuilt).groups, laid_out(&tree).groups);
        assert!(rebuilt.is_active(2));
    }

    #[test]
    fn a_folded_group_is_saved_and_old_text_loads_open() {
        let mut tree = editor();
        assert!(tree.collapse(0, true));
        let text = tree.plan().expect("plan").to_text(name);
        assert!(text.contains("collapsed(0: tools)"), "{text}");
        let back = DockTree::from_plan(&DockPlan::from_text(&text, parse).expect("parses"));
        assert!(back.is_collapsed(0));
        assert!(!back.is_collapsed(1));
        assert_eq!(laid_out(&back).groups, laid_out(&tree).groups);

        let old = "row(0.25, tabs(0: tools), col(0.7, tabs(1: canvas, preview), tabs(0: layers)))";
        let tree = DockTree::from_plan(&DockPlan::from_text(old, parse).expect("parses"));
        assert!(!tree.is_collapsed(0));
    }

    #[test]
    fn any_name_reads_back_the_same() {
        let names = [
            r"C:\work\a (copy).rs",
            "x, y: z",
            r#"say "hi""#,
            "  padded ",
            "",
            "plain",
        ];
        let plan = DockPlan::Split {
            axis: Axis::Row,
            ratio: 0.5,
            first: Box::new(DockPlan::Tabs {
                panels: vec![0, 1, 2],
                active: 1,
            }),
            second: Box::new(DockPlan::Tabs {
                panels: vec![3, 4, 5],
                active: 0,
            }),
        };
        let text = plan.to_text(|p: usize| names[p].to_string());
        assert!(text.contains(", plain)"), "plain names stay bare: {text}");
        let back = DockPlan::from_text(&text, |s| names.iter().position(|n| *n == s));
        assert_eq!(back, Some(plan), "{text}");
        assert!(
            DockPlan::from_text(r#"tabs(0: "open)"#, parse).is_none(),
            "unclosed quote"
        );
    }

    #[test]
    fn bad_or_stale_text_is_none() {
        assert!(DockPlan::from_text("tabs(0: tools", parse).is_none());
        assert!(
            DockPlan::from_text("tabs(0: brushes)", parse).is_none(),
            "unknown panel"
        );
        assert!(DockPlan::from_text("row(x, tabs(0: tools), tabs(0: canvas))", parse).is_none());
        assert!(DockPlan::from_text("tabs(0: tools) extra", parse).is_none());
    }

    #[test]
    fn nesting_past_the_limit_is_refused() {
        let nest = |depth: usize| {
            let mut text = "tabs(0: tools)".to_string();
            for _ in 0..depth {
                text = format!("row(0.5, {text}, tabs(0: canvas))");
            }
            text
        };
        assert!(DockPlan::from_text(&nest(10), parse).is_some());
        assert!(DockPlan::from_text(&nest(100), parse).is_none());
    }

    #[test]
    fn rebuilding_repairs_what_it_can() {
        let plan = DockPlan::Split {
            axis: Axis::Row,
            ratio: 7.0,
            first: Box::new(DockPlan::Tabs {
                panels: vec![0, 1],
                active: 9,
            }),
            second: Box::new(DockPlan::Tabs {
                panels: vec![1],
                active: 0,
            }),
        };
        let tree = DockTree::from_plan(&plan);
        assert_eq!(
            tree.plan(),
            Some(DockPlan::Tabs {
                panels: vec![0, 1],
                active: 1,
            })
        );
    }
}
