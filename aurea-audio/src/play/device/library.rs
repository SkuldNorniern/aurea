//! Libraries a program can do without, looked for as it runs.

use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr::NonNull;

unsafe extern "C" {
    fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
}

/// Finds all functions at once.
const NOW: c_int = 2;

/// A library, never closed again.
pub(super) struct Library(NonNull<c_void>);

impl Library {
    pub(super) fn open(name: &CStr) -> Option<Self> {
        // SAFETY: the name ends with a zero.
        NonNull::new(unsafe { dlopen(name.as_ptr(), NOW) }).map(Self)
    }

    pub(super) fn find(&self, name: &CStr) -> Option<NonNull<c_void>> {
        // SAFETY: the library is open, and the name ends with a zero.
        NonNull::new(unsafe { dlsym(self.0.as_ptr(), name.as_ptr()) })
    }
}

/// A struct of functions of a library, with `find` to get them all, or none.
macro_rules! functions {
    ($name:ident { $($function:ident: $symbol:literal fn($($arg:ty),*) $(-> $result:ty)?,)* }) => {
        #[derive(Clone, Copy)]
        struct $name {
            $($function: unsafe extern "C" fn($($arg),*) $(-> $result)?,)*
        }

        impl $name {
            fn find(library: &Library) -> Option<Self> {
                // SAFETY: the types are those of the library's own header.
                Some(unsafe {
                    Self {
                        $($function: transmute::<
                            NonNull<c_void>,
                            unsafe extern "C" fn($($arg),*) $(-> $result)?,
                        >(library.find($symbol)?),)*
                    }
                })
            }
        }
    };
}
pub(super) use functions;
