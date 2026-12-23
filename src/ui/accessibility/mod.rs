//! Native accessibility for canvas controls. The types and the calls widgets make are the same in
//! every build; without the `accessibility` feature the calls do nothing.

#[cfg(all(feature = "accessibility", any(target_os = "ios", test)))]
mod flat;
#[cfg(feature = "accessibility")]
mod platform;
#[cfg(feature = "accessibility")]
mod tree;

#[cfg(feature = "accessibility")]
mod native;
#[cfg(not(feature = "accessibility"))]
mod off;
mod types;

#[cfg(feature = "accessibility")]
pub(crate) use tree::{Bridge, Generation};
pub use types::{Action, ActionData, Live, Node, Role, Toggled};

#[cfg(not(feature = "accessibility"))]
pub(crate) use off::{Bridge, Generation};

use crate::render::Rect;
use crate::ui::component::editable::Typing;
use crate::ui::text_edit::{Direction, Rules, Step, TextEdit};

/// An action requested by an assistive technology for a custom control.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct AccessibleAction {
    /// The action requested.
    pub action: Action,
    /// Its data, if any.
    pub data: Option<ActionData>,
}

/// The tree the ui built in its last frame, as plain data. Empty without the `accessibility`
/// feature, before the first frame, and unless snapshots are on or a screen reader is active.
///
/// ```rust,no_run
/// # use aurea::ui::UiState;
/// # use aurea::ui::accessibility::Role;
/// # fn f(state: &mut UiState<u8>) {
/// state.set_accessibility_snapshots(true);
/// // After a frame has drawn the controls:
/// let tree = state.accessibility_snapshot();
/// if let Some(save) = tree.find(Role::Button, "Save") {
///     println!("save is at {:?}", save.bounds());
/// }
/// # }
/// ```
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AccessibilityTree {
    nodes: Vec<AccessibleNode>,
}

impl AccessibilityTree {
    /// The window first, then its controls in reading order.
    pub fn nodes(&self) -> impl Iterator<Item = &AccessibleNode> {
        self.nodes.iter()
    }

    /// The first node with `role` and exactly `name`.
    pub fn find(&self, role: Role, name: &str) -> Option<&AccessibleNode> {
        self.nodes()
            .find(|node| node.role == role && node.name == name)
    }
}

/// A node of an [`AccessibilityTree`].
#[derive(Clone, Debug, PartialEq)]
pub struct AccessibleNode {
    id: u64,
    role: Role,
    name: String,
    description: String,
    value: Option<String>,
    bounds: Option<Rect>,
    toggled: Option<Toggled>,
    selected: bool,
    disabled: bool,
    focused: bool,
    children: Vec<u64>,
    actions: Vec<Action>,
}

impl AccessibleNode {
    /// What assistive technologies may ask of it.
    pub fn actions(&self) -> &[Action] {
        &self.actions
    }

    /// Unique within its tree.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// What kind of control it is.
    pub fn role(&self) -> Role {
        self.role
    }

    /// What a screen reader says first; empty when the node has none.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The text a screen reader says after the name.
    pub fn description(&self) -> &str {
        &self.description
    }

    /// The text of a field, or a number as it is spoken.
    pub fn value(&self) -> Option<&str> {
        self.value.as_deref()
    }

    /// In the ui's coordinates.
    pub fn bounds(&self) -> Option<Rect> {
        self.bounds
    }

    /// On or off, for a check box, switch or toggle.
    pub fn toggled(&self) -> Option<Toggled> {
        self.toggled
    }

    /// Picked, as a tab or a row is.
    pub fn is_selected(&self) -> bool {
        self.selected
    }

    /// Not enabled, so it takes no input.
    pub fn is_disabled(&self) -> bool {
        self.disabled
    }

    /// Holds keyboard focus.
    pub fn is_focused(&self) -> bool {
        self.focused
    }

    /// See [`is_selected`](Self::is_selected).
    #[deprecated(since = "0.2.0", note = "use `is_selected`")]
    pub fn selected(&self) -> bool {
        self.selected
    }

    /// See [`is_disabled`](Self::is_disabled).
    #[deprecated(since = "0.2.0", note = "use `is_disabled`")]
    pub fn disabled(&self) -> bool {
        self.disabled
    }

    /// See [`is_focused`](Self::is_focused).
    #[deprecated(since = "0.2.0", note = "use `is_focused`")]
    pub fn focused(&self) -> bool {
        self.focused
    }

    /// The ids of the nodes inside this one.
    pub fn children(&self) -> &[u64] {
        &self.children
    }
}

pub(crate) fn edit_value(
    edit: &mut TextEdit,
    text: &mut String,
    rules: Rules<'_>,
    actions: Vec<AccessibleAction>,
) -> Typing {
    let mut changed = false;
    for action in actions.into_iter().filter(|_| !rules.read_only) {
        if action.action == Action::SetValue
            && let Some(ActionData::Value(value)) = action.data
            && value.as_ref() != text
        {
            edit.set_preedit(text, "", None);
            edit.select_all(text);
            changed |= if value.is_empty() {
                edit.delete(text, Step::Char, Direction::Back)
            } else {
                edit.insert(text, &value, rules)
            };
        }
    }
    Typing {
        changed,
        moved: changed,
        ..Default::default()
    }
}

/// Writes a numeric control's value and range to `node`, with the value as it is spoken unless the
/// control names its own value text. Set that text after this call.
pub(crate) fn set_numeric(node: &mut Node, value: f64, (lo, hi): (f64, f64)) {
    // unchanged: skip the text, which would be formatted and copied again
    if node.numeric_value() == Some(value)
        && node.min_numeric_value() == Some(lo)
        && node.max_numeric_value() == Some(hi)
    {
        return;
    }
    node.set_value(spoken_number(value, lo, hi));
    node.set_numeric_value(value);
    node.set_min_numeric_value(lo);
    node.set_max_numeric_value(hi);
}

/// A number as a screen reader says it in `lo..=hi`: a percent of a 0..1 or 0..100 range, else
/// the number to two places.
pub(crate) fn spoken_number(value: f64, lo: f64, hi: f64) -> String {
    if (lo, hi) == (0.0, 1.0) {
        format!("{:.0}%", value * 100.0)
    } else if (lo, hi) == (0.0, 100.0) {
        format!("{value:.0}%")
    } else {
        plain_number(value)
    }
}

/// A number to two places, without trailing zeros.
pub(crate) fn plain_number(value: f64) -> String {
    let text = format!("{value:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

#[cfg(test)]
mod tests {
    #[allow(unused_imports)]
    use super::*;

    #[cfg(all(test, feature = "accessibility"))]
    mod spoken {
        use super::*;

        #[test]
        fn a_slider_without_value_text_speaks_its_share_of_the_range() {
            let mut node = Node::new(Role::Slider);
            set_numeric(&mut node, 0.6, (0.0, 1.0));
            assert_eq!(node.value(), Some("60%"));
            set_numeric(&mut node, 60.0, (0.0, 100.0));
            assert_eq!(node.value(), Some("60%"));
            set_numeric(&mut node, 210.0, (0.0, 360.0));
            assert_eq!(node.value(), Some("210"));
            set_numeric(&mut node, -2.5, (-10.0, 10.0));
            assert_eq!(node.value(), Some("-2.5"));
        }
    }

    fn value(value: &str) -> Vec<AccessibleAction> {
        vec![AccessibleAction {
            action: Action::SetValue,
            data: Some(ActionData::Value(value.into())),
        }]
    }

    #[test]
    fn assistive_value_updates_follow_field_rules_and_remain_undoable() {
        let mut text = "old".to_string();
        let mut edit = TextEdit::new();
        let rules = Rules {
            max_chars: Some(5),
            multiline: true,
            ..Rules::default()
        };
        assert!(edit_value(&mut edit, &mut text, rules, value("한국\r\nmore")).changed);
        assert_eq!(text, "한국\nmo");
        assert!(edit.undo(&mut text));
        assert_eq!(text, "old");
        assert!(edit_value(&mut edit, &mut text, rules, value("")).changed);
        assert!(text.is_empty());
        assert!(edit.undo(&mut text));
        assert_eq!(text, "old");
    }
}
