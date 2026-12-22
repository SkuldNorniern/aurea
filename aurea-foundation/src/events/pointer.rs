//! Mouse buttons, the kind of pointer behind a mouse event, and the buttons held at one moment.

/// A mouse button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MouseButton {
    /// The left button.
    Left,
    /// The right button.
    Right,
    /// The middle button.
    Middle,
    /// Any other button, by its raw number.
    Other(u8),
}

/// What moves the pointer behind a mouse event. Hosts send a pen's contact and a finger's as mouse
/// events too, so widgets work with either; this tells them apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum PointerKind {
    /// A mouse or a touchpad.
    #[default]
    Mouse,
    /// A finger on a touch screen.
    Touch,
    /// A pen, or its eraser.
    Pen,
}

impl PointerKind {
    /// Reads the kind from a native mouse event's modifier bits, where it rides above the keys.
    ///
    /// ```
    /// use aurea_foundation::PointerKind;
    ///
    /// assert_eq!(PointerKind::from_bits(0), PointerKind::Mouse);
    /// assert_eq!(PointerKind::from_bits(0x2_0000), PointerKind::Touch);
    /// assert_eq!(PointerKind::from_bits(0x1_0000), PointerKind::Pen);
    /// ```
    pub fn from_bits(bits: u32) -> Self {
        if bits & 0x1_0000 != 0 {
            Self::Pen
        } else if bits & 0x2_0000 != 0 {
            Self::Touch
        } else {
            Self::Mouse
        }
    }
}

impl MouseButton {
    /// Reads a button from its raw number.
    ///
    /// ```
    /// use aurea_foundation::MouseButton;
    ///
    /// assert_eq!(MouseButton::from_raw(1), MouseButton::Right);
    /// assert_eq!(MouseButton::from_raw(4), MouseButton::Other(4));
    /// ```
    pub fn from_raw(button: u8) -> Self {
        match button {
            0 => Self::Left,
            1 => Self::Right,
            2 => Self::Middle,
            other => Self::Other(other),
        }
    }
}

impl MouseButton {
    /// The number [`MouseButton::from_raw`] reads this button from.
    ///
    /// ```
    /// use aurea_foundation::MouseButton;
    ///
    /// assert_eq!(MouseButton::Middle.to_raw(), 2);
    /// assert_eq!(MouseButton::from_raw(MouseButton::Other(9).to_raw()), MouseButton::Other(9));
    /// ```
    pub fn to_raw(self) -> u8 {
        match self {
            Self::Left => 0,
            Self::Right => 1,
            Self::Middle => 2,
            Self::Other(n) => n,
        }
    }
}

/// The mouse buttons held at one moment.
///
/// ```
/// use aurea_foundation::{MouseButton, MouseButtons};
///
/// let held = MouseButtons::from_bits(0b011);
/// assert!(held.contains(MouseButton::Left));
/// assert!(held.contains(MouseButton::Right));
/// assert!(!held.contains(MouseButton::Middle));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct MouseButtons(u8);

impl MouseButtons {
    /// Reads the buttons from a bit set. Bit `n` is the button [`MouseButton::to_raw`] numbers `n`.
    /// Bits above 7 are dropped.
    pub fn from_bits(bits: u32) -> Self {
        Self(u8::try_from(bits & 0xFF).unwrap_or(0))
    }

    /// The buttons as a bit set.
    pub fn bits(self) -> u8 {
        self.0
    }

    /// Whether no buttons are held.
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Whether `button` is held.
    pub fn contains(self, button: MouseButton) -> bool {
        let n = button.to_raw();
        n < 8 && self.0 & (1 << n) != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::Modifiers;

    #[test]
    fn pointer_kinds_ride_above_the_modifier_keys() {
        // NG_POINTER_PEN and NG_POINTER_TOUCH in common/input.h
        assert_eq!(PointerKind::from_bits(0x1_0000 | 0b0011), PointerKind::Pen);
        assert_eq!(PointerKind::from_bits(0x2_0000), PointerKind::Touch);
        assert_eq!(PointerKind::from_bits(0b1111), PointerKind::Mouse);
        let mods = Modifiers::from_bits(0x3_0001);
        assert!(mods.shift && !mods.ctrl && !mods.alt && !mods.meta);
    }
}
