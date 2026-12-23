//! What a control is to assistive technologies, in Aurea's own terms. The platform bridge turns
//! these into the system's.
#![allow(
    missing_docs,
    reason = "variants and accessors are what their names say; the rest is documented"
)]

use crate::render::Rect;

/// What kind of control a node is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Role {
    /// Groups others and is read as nothing itself.
    #[default]
    GenericContainer,
    /// The window the controls are in.
    Window,
    Alert,
    AlertDialog,
    Button,
    /// The button Enter presses.
    DefaultButton,
    CheckBox,
    ComboBox,
    Dialog,
    DisclosureTriangle,
    Heading,
    Image,
    Label,
    Link,
    MenuItem,
    MenuItemCheckBox,
    MenuItemRadio,
    Paragraph,
    ProgressIndicator,
    RadioButton,
    ScrollBar,
    Slider,
    SpinButton,
    Splitter,
    Switch,
    Tab,
    TextInput,
    MultilineTextInput,
    PasswordInput,
    EmailInput,
    NumberInput,
    PhoneNumberInput,
    SearchInput,
    UrlInput,
}

/// What an assistive technology asks a control to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Action {
    Click,
    Focus,
    Increment,
    Decrement,
    /// Set the value to the request's [`ActionData`].
    SetValue,
}

/// What comes with an [`Action`].
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum ActionData {
    NumericValue(f64),
    Value(Box<str>),
}

/// How a node's changes are announced.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Live {
    /// After what is being said.
    Polite,
    /// Right away.
    Assertive,
}

/// The state of a check box, switch or toggle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Toggled {
    False,
    True,
    /// Some of what it stands for is on.
    Mixed,
}

impl From<bool> for Toggled {
    fn from(on: bool) -> Self {
        if on { Self::True } else { Self::False }
    }
}

/// One control as assistive technologies see it.
///
/// ```
/// use aurea::ui::accessibility::{Action, Node, Role};
///
/// let mut volume = Node::new(Role::Slider);
/// volume.set_label("Volume");
/// volume.set_numeric_value(0.4);
/// volume.add_action(Action::Increment);
/// assert!(volume.supports_action(Action::Increment));
/// assert_eq!(volume.label(), Some("Volume"));
/// ```
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Node {
    role: Role,
    label: Option<Box<str>>,
    value: Option<Box<str>>,
    description: Option<Box<str>>,
    toggled: Option<Toggled>,
    expanded: Option<bool>,
    selected: Option<bool>,
    disabled: bool,
    live: Option<Live>,
    numeric_value: Option<f64>,
    min_numeric_value: Option<f64>,
    max_numeric_value: Option<f64>,
    numeric_value_step: Option<f64>,
    actions: Vec<Action>,
    /// In the ui's coordinates; the bridge sets it from where the control was drawn.
    bounds: Option<Rect>,
}

impl Node {
    /// A node of `role` with nothing else set.
    pub fn new(role: Role) -> Self {
        Self {
            role,
            ..Self::default()
        }
    }

    pub fn role(&self) -> Role {
        self.role
    }

    pub fn set_role(&mut self, role: Role) {
        self.role = role;
    }

    /// The name, read first by a screen reader.
    pub fn label(&self) -> Option<&str> {
        self.label.as_deref()
    }

    pub fn set_label(&mut self, label: impl Into<Box<str>>) {
        self.label = Some(label.into());
    }

    /// The text of a field, or a number as it is spoken.
    pub fn value(&self) -> Option<&str> {
        self.value.as_deref()
    }

    pub fn set_value(&mut self, value: impl Into<Box<str>>) {
        self.value = Some(value.into());
    }

    pub fn clear_value(&mut self) {
        self.value = None;
    }

    /// The description, read after the label.
    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }

    pub fn set_description(&mut self, description: impl Into<Box<str>>) {
        self.description = Some(description.into());
    }

    pub fn clear_description(&mut self) {
        self.description = None;
    }

    pub fn toggled(&self) -> Option<Toggled> {
        self.toggled
    }

    pub fn set_toggled(&mut self, toggled: Toggled) {
        self.toggled = Some(toggled);
    }

    pub fn clear_toggled(&mut self) {
        self.toggled = None;
    }

    pub fn is_expanded(&self) -> Option<bool> {
        self.expanded
    }

    pub fn set_expanded(&mut self, expanded: bool) {
        self.expanded = Some(expanded);
    }

    pub fn is_selected(&self) -> Option<bool> {
        self.selected
    }

    pub fn set_selected(&mut self, selected: bool) {
        self.selected = Some(selected);
    }

    pub fn is_disabled(&self) -> bool {
        self.disabled
    }

    pub fn set_disabled(&mut self) {
        self.disabled = true;
    }

    pub fn clear_disabled(&mut self) {
        self.disabled = false;
    }

    pub fn live(&self) -> Option<Live> {
        self.live
    }

    pub fn set_live(&mut self, live: Live) {
        self.live = Some(live);
    }

    pub fn numeric_value(&self) -> Option<f64> {
        self.numeric_value
    }

    pub fn set_numeric_value(&mut self, value: f64) {
        self.numeric_value = Some(value);
    }

    pub fn min_numeric_value(&self) -> Option<f64> {
        self.min_numeric_value
    }

    pub fn set_min_numeric_value(&mut self, value: f64) {
        self.min_numeric_value = Some(value);
    }

    pub fn max_numeric_value(&self) -> Option<f64> {
        self.max_numeric_value
    }

    pub fn set_max_numeric_value(&mut self, value: f64) {
        self.max_numeric_value = Some(value);
    }

    pub fn numeric_value_step(&self) -> Option<f64> {
        self.numeric_value_step
    }

    pub fn set_numeric_value_step(&mut self, step: f64) {
        self.numeric_value_step = Some(step);
    }

    /// Lets assistive technologies ask for `action`.
    pub fn add_action(&mut self, action: Action) {
        if !self.actions.contains(&action) {
            self.actions.push(action);
        }
    }

    pub fn supports_action(&self, action: Action) -> bool {
        self.actions.contains(&action)
    }

    pub fn actions(&self) -> &[Action] {
        &self.actions
    }

    /// Where the control is, in the ui's coordinates.
    pub fn bounds(&self) -> Option<Rect> {
        self.bounds
    }

    #[cfg_attr(not(feature = "accessibility"), allow(dead_code))]
    pub(crate) fn set_bounds(&mut self, bounds: Rect) {
        self.bounds = Some(bounds);
    }
}
