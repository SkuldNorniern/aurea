//! The `builders!` macro: one by-value setter per field, for the style structs.

/// Adds a setter named after each listed field, which takes the new value and returns the struct.
macro_rules! builders {
    ($ty:ident $(<$lt:lifetime>)? { $($field:ident : $t:ty),+ $(,)? }) => {
        impl $(<$lt>)? $ty $(<$lt>)? {
            $(
                #[doc = concat!("Sets `", stringify!($field), "`.")]
                #[must_use = "the setter returns the changed value"]
                pub fn $field(mut self, $field: $t) -> Self {
                    self.$field = $field;
                    self
                }
            )+
        }
    };
}

pub(crate) use builders;
