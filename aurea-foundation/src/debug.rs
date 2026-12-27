//! `Debug` for types that hold what has none, such as callbacks and platform handles.

/// Writes `Debug` for a type from its name and the fields that tell something.
///
/// ```
/// struct Button(fn());
/// aurea_foundation::opaque_debug!([] Button, "Button" {});
///
/// assert_eq!(format!("{:?}", Button(|| {})), "Button { .. }");
/// ```
#[macro_export]
macro_rules! opaque_debug {
    ($([$($generic:tt)*] $type:ty, $name:literal { $($field:ident),* })+) => {$(
        impl<$($generic)*> ::core::fmt::Debug for $type {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                f.debug_struct($name)
                    $(.field(::core::stringify!($field), &self.$field))*
                    .finish_non_exhaustive()
            }
        }
    )+};
}
