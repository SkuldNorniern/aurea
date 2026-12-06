//! Aurea's accessibility types in AccessKit's terms, for the platform bridge.

use accesskit::{Action, ActionData, Live, Node, Rect, Role, Toggled};

use super::types as ours;

/// `from` as AccessKit's node, its bounds as the bridge places them.
pub(super) fn node(from: &ours::Node) -> Node {
    let mut node = Node::new(role(from.role()));
    text(from, &mut node);
    states(from, &mut node);
    numbers(from, &mut node);
    for &action in from.actions() {
        node.add_action(native_action(action));
    }
    if let Some(b) = from.bounds() {
        node.set_bounds(Rect::new(
            f64::from(b.x),
            f64::from(b.y),
            f64::from(b.right()),
            f64::from(b.bottom()),
        ));
    }
    node
}

fn text(from: &ours::Node, node: &mut Node) {
    if let Some(label) = from.label() {
        node.set_label(label);
    }
    if let Some(value) = from.value() {
        node.set_value(value);
    }
    if let Some(description) = from.description() {
        node.set_description(description);
    }
}

fn states(from: &ours::Node, node: &mut Node) {
    if let Some(toggled) = from.toggled() {
        node.set_toggled(match toggled {
            ours::Toggled::False => Toggled::False,
            ours::Toggled::True => Toggled::True,
            ours::Toggled::Mixed => Toggled::Mixed,
        });
    }
    if let Some(expanded) = from.is_expanded() {
        node.set_expanded(expanded);
    }
    if let Some(selected) = from.is_selected() {
        node.set_selected(selected);
    }
    if from.is_disabled() {
        node.set_disabled();
    }
    if let Some(live) = from.live() {
        node.set_live(match live {
            ours::Live::Assertive => Live::Assertive,
            ours::Live::Polite => Live::Polite,
        });
    }
}

fn numbers(from: &ours::Node, node: &mut Node) {
    if let Some(value) = from.numeric_value() {
        node.set_numeric_value(value);
    }
    if let Some(min) = from.min_numeric_value() {
        node.set_min_numeric_value(min);
    }
    if let Some(max) = from.max_numeric_value() {
        node.set_max_numeric_value(max);
    }
    if let Some(step) = from.numeric_value_step() {
        node.set_numeric_value_step(step);
    }
}

/// What AccessKit asks, when it is one Aurea's controls take.
pub(super) fn action(from: Action) -> Option<ours::Action> {
    Some(match from {
        Action::Click => ours::Action::Click,
        Action::Focus => ours::Action::Focus,
        Action::Increment => ours::Action::Increment,
        Action::Decrement => ours::Action::Decrement,
        Action::SetValue => ours::Action::SetValue,
        _ => return None,
    })
}

pub(super) fn action_data(from: ActionData) -> Option<ours::ActionData> {
    Some(match from {
        ActionData::NumericValue(value) => ours::ActionData::NumericValue(value),
        ActionData::Value(value) => ours::ActionData::Value(value),
        _ => return None,
    })
}

fn native_action(from: ours::Action) -> Action {
    match from {
        ours::Action::Click => Action::Click,
        ours::Action::Focus => Action::Focus,
        ours::Action::Increment => Action::Increment,
        ours::Action::Decrement => Action::Decrement,
        ours::Action::SetValue => Action::SetValue,
    }
}

fn role(from: ours::Role) -> Role {
    match from {
        ours::Role::GenericContainer => Role::GenericContainer,
        ours::Role::Window => Role::Window,
        ours::Role::Alert => Role::Alert,
        ours::Role::AlertDialog => Role::AlertDialog,
        ours::Role::Button => Role::Button,
        ours::Role::DefaultButton => Role::DefaultButton,
        ours::Role::CheckBox => Role::CheckBox,
        ours::Role::ComboBox => Role::ComboBox,
        ours::Role::Dialog => Role::Dialog,
        ours::Role::DisclosureTriangle => Role::DisclosureTriangle,
        ours::Role::Heading => Role::Heading,
        ours::Role::Image => Role::Image,
        ours::Role::Label => Role::Label,
        ours::Role::Link => Role::Link,
        ours::Role::MenuItem => Role::MenuItem,
        ours::Role::MenuItemCheckBox => Role::MenuItemCheckBox,
        ours::Role::MenuItemRadio => Role::MenuItemRadio,
        ours::Role::Paragraph => Role::Paragraph,
        ours::Role::ProgressIndicator => Role::ProgressIndicator,
        ours::Role::RadioButton => Role::RadioButton,
        ours::Role::ScrollBar => Role::ScrollBar,
        ours::Role::Slider => Role::Slider,
        ours::Role::SpinButton => Role::SpinButton,
        ours::Role::Splitter => Role::Splitter,
        ours::Role::Switch => Role::Switch,
        ours::Role::Tab => Role::Tab,
        ours::Role::TextInput => Role::TextInput,
        ours::Role::MultilineTextInput => Role::MultilineTextInput,
        ours::Role::PasswordInput => Role::PasswordInput,
        ours::Role::EmailInput => Role::EmailInput,
        ours::Role::NumberInput => Role::NumberInput,
        ours::Role::PhoneNumberInput => Role::PhoneNumberInput,
        ours::Role::SearchInput => Role::SearchInput,
        ours::Role::UrlInput => Role::UrlInput,
    }
}
