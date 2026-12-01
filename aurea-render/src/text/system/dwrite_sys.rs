//! Raw DirectWrite COM bindings: the interfaces and methods the text rasterizer calls, with their
//! vtable slots in the order DirectWrite lays them out. A vtable lists the slots up to its last
//! method used and names the others `Slot`. Each method calls through the vtable of a live object;
//! `dwrite::Com` holds the references that keep them live.

use core::ffi::c_void;
use core::ptr::{null, null_mut};

pub(super) type Hresult = i32;
pub(super) type Bool = i32;
/// A vtable entry this module does not call.
pub(super) type Slot = *const c_void;

pub(super) const S_OK: Hresult = 0;
pub(super) const E_FAIL: Hresult = -2_147_467_259;
pub(super) const E_NOINTERFACE: Hresult = -2_147_467_262;

pub(super) fn succeeded(hr: Hresult) -> bool {
    hr >= 0
}

/// `DWRITE_FACTORY_TYPE_SHARED`.
pub(super) const FACTORY_TYPE_SHARED: u32 = 0;
/// `DWRITE_FONT_SIMULATIONS_NONE`.
pub(super) const FONT_SIMULATIONS_NONE: u32 = 0;
/// `DWRITE_FONT_STRETCH_NORMAL`.
pub(super) const FONT_STRETCH_NORMAL: u32 = 5;
/// `DWRITE_FONT_STYLE_NORMAL`.
pub(super) const FONT_STYLE_NORMAL: u32 = 0;
/// `DWRITE_FONT_STYLE_ITALIC`.
pub(super) const FONT_STYLE_ITALIC: u32 = 2;
/// `DWRITE_RENDERING_MODE_NATURAL`: smooths across only. Crisp rows for hinted TrueType.
pub(super) const RENDERING_MODE_NATURAL: u32 = 4;
/// `DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC`: smooths vertically too, so a thin CFF stroke between
/// two pixel rows still inks them.
pub(super) const RENDERING_MODE_NATURAL_SYMMETRIC: u32 = 5;
/// `DWRITE_MEASURING_MODE_NATURAL`.
pub(super) const MEASURING_MODE_NATURAL: u32 = 0;
/// `DWRITE_TEXTURE_CLEARTYPE_3x1`.
pub(super) const TEXTURE_CLEARTYPE_3X1: u32 = 1;

/// A COM interface identifier.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

const fn guid(data1: u32, data2: u16, data3: u16, data4: [u8; 8]) -> Guid {
    Guid {
        data1,
        data2,
        data3,
        data4,
    }
}

/// A COM interface whose identifier `QueryInterface` asks for.
pub(super) trait Interface {
    const IID: Guid;
}

#[link(name = "dwrite")]
#[allow(non_snake_case)]
unsafe extern "system" {
    /// `DWriteCreateFactory`.
    pub(super) fn DWriteCreateFactory(
        factory_type: u32,
        iid: *const Guid,
        factory: *mut *mut c_void,
    ) -> Hresult;
}

/// `DWRITE_FONT_METRICS`.
#[repr(C)]
#[derive(Default)]
pub(super) struct FontMetrics {
    pub(super) design_units_per_em: u16,
    pub(super) ascent: u16,
    pub(super) descent: u16,
    pub(super) line_gap: i16,
    pub(super) cap_height: u16,
    pub(super) x_height: u16,
    pub(super) underline_position: i16,
    pub(super) underline_thickness: u16,
    pub(super) strikethrough_position: i16,
    pub(super) strikethrough_thickness: u16,
}

/// `DWRITE_GLYPH_RUN`.
#[repr(C)]
pub(super) struct GlyphRun {
    pub(super) font_face: *mut IDWriteFontFace,
    pub(super) font_em_size: f32,
    pub(super) glyph_count: u32,
    pub(super) glyph_indices: *const u16,
    pub(super) glyph_advances: *const f32,
    pub(super) glyph_offsets: *const c_void,
    pub(super) is_sideways: Bool,
    pub(super) bidi_level: u32,
}

/// `DWRITE_FONT_AXIS_VALUE`.
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct AxisValue {
    pub(super) tag: u32,
    pub(super) value: f32,
}

/// `RECT`.
#[repr(C)]
#[derive(Default)]
pub(super) struct Rect {
    pub(super) left: i32,
    pub(super) top: i32,
    pub(super) right: i32,
    pub(super) bottom: i32,
}

macro_rules! interface {
    ($name:ident, $vtbl:ident) => {
        /// A COM object with this interface; its first word points at the vtable.
        #[repr(C)]
        pub(super) struct $name {
            pub(super) vtbl: *const $vtbl,
        }

        impl $name {
            fn this(&self) -> *mut c_void {
                (self as *const Self).cast_mut().cast()
            }

            fn vtbl(&self) -> &$vtbl {
                // SAFETY: a live object's vtable pointer names a static table of this interface.
                unsafe { &*self.vtbl }
            }
        }
    };
}

#[repr(C)]
pub(super) struct IUnknownVtbl {
    pub(super) query_interface:
        unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> Hresult,
    pub(super) add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    pub(super) release: unsafe extern "system" fn(*mut c_void) -> u32,
}

interface!(IUnknown, IUnknownVtbl);

impl Interface for IUnknown {
    const IID: Guid = guid(0, 0, 0, [0xc0, 0, 0, 0, 0, 0, 0, 0x46]);
}

impl IUnknown {
    /// Asks for another interface of this object, written to `out`.
    pub(super) unsafe fn query_interface(
        &self,
        iid: *const Guid,
        out: *mut *mut c_void,
    ) -> Hresult {
        // SAFETY: the object is live, and `out` and `iid` are valid for the call.
        unsafe { (self.vtbl().query_interface)(self.this(), iid, out) }
    }

    /// Adds a reference the caller releases.
    pub(super) unsafe fn add_ref(&self) {
        // SAFETY: the object is live.
        unsafe { (self.vtbl().add_ref)(self.this()) };
    }

    /// Gives back one reference.
    pub(super) unsafe fn release(&self) {
        // SAFETY: the object is live and the caller owns the reference it releases.
        unsafe { (self.vtbl().release)(self.this()) };
    }
}

#[repr(C)]
pub(super) struct IDWriteFactoryVtbl {
    pub(super) unknown: IUnknownVtbl,
    pub(super) get_system_font_collection:
        unsafe extern "system" fn(*mut c_void, *mut *mut c_void, Bool) -> Hresult,
    pub(super) _collections: [Slot; 4],
    pub(super) create_custom_font_file_reference: unsafe extern "system" fn(
        *mut c_void,
        *const c_void,
        u32,
        *mut c_void,
        *mut *mut c_void,
    ) -> Hresult,
    pub(super) create_font_face: unsafe extern "system" fn(
        *mut c_void,
        u32,
        u32,
        *const *mut c_void,
        u32,
        u32,
        *mut *mut c_void,
    ) -> Hresult,
    pub(super) _rendering: [Slot; 3],
    pub(super) register_font_file_loader:
        unsafe extern "system" fn(*mut c_void, *mut c_void) -> Hresult,
    pub(super) _loaders_and_text: [Slot; 9],
    pub(super) create_glyph_run_analysis: unsafe extern "system" fn(
        *mut c_void,
        *const GlyphRun,
        f32,
        *const c_void,
        u32,
        u32,
        f32,
        f32,
        *mut *mut c_void,
    ) -> Hresult,
}

interface!(IDWriteFactory, IDWriteFactoryVtbl);

impl Interface for IDWriteFactory {
    const IID: Guid = guid(
        0xb859_ee5a,
        0xd838,
        0x4b5b,
        [0xa2, 0xe8, 0x1a, 0xdc, 0x7d, 0x93, 0xdb, 0x48],
    );
}

impl IDWriteFactory {
    /// The installed fonts, written to `out`.
    pub(super) unsafe fn get_system_font_collection(
        &self,
        out: *mut *mut IDWriteFontCollection,
        check_for_updates: Bool,
    ) -> Hresult {
        // SAFETY: the object is live; `out` takes one pointer.
        unsafe {
            (self.vtbl().get_system_font_collection)(self.this(), out.cast(), check_for_updates)
        }
    }

    /// A font file reference for `key`, read by `loader`, written to `out`.
    pub(super) unsafe fn create_custom_font_file_reference(
        &self,
        key: *const c_void,
        key_size: u32,
        loader: *mut c_void,
        out: *mut *mut IDWriteFontFile,
    ) -> Hresult {
        // SAFETY: the object is live; `key` holds `key_size` bytes, `loader` is registered, and
        // `out` takes one pointer.
        unsafe {
            (self.vtbl().create_custom_font_file_reference)(
                self.this(),
                key,
                key_size,
                loader,
                out.cast(),
            )
        }
    }

    /// A face of the `count` font files at `files`, starting at face `index`, written to `out`.
    pub(super) unsafe fn create_font_face(
        &self,
        face_type: u32,
        count: u32,
        files: *const *mut IDWriteFontFile,
        index: u32,
        out: *mut *mut IDWriteFontFace,
    ) -> Hresult {
        // SAFETY: the object is live; `files` holds `count` file pointers, alive for the call.
        unsafe {
            (self.vtbl().create_font_face)(
                self.this(),
                face_type,
                count,
                files.cast(),
                index,
                0,
                out.cast(),
            )
        }
    }

    /// Makes `loader` available to the files it creates.
    pub(super) unsafe fn register_font_file_loader(&self, loader: *mut c_void) -> Hresult {
        // SAFETY: the object is live and `loader` lives as long as the factory uses it.
        unsafe { (self.vtbl().register_font_file_loader)(self.this(), loader) }
    }

    /// The analysis of `run` at one pixel per DIP in rendering `mode`, written to `out`.
    pub(super) unsafe fn create_glyph_run_analysis(
        &self,
        run: &GlyphRun,
        mode: u32,
        out: *mut *mut IDWriteGlyphRunAnalysis,
    ) -> Hresult {
        // SAFETY: the object is live; `run` and the glyphs it points at outlive the call.
        unsafe {
            (self.vtbl().create_glyph_run_analysis)(
                self.this(),
                run,
                1.0,
                null(),
                mode,
                MEASURING_MODE_NATURAL,
                0.0,
                0.0,
                out.cast(),
            )
        }
    }
}

#[repr(C)]
pub(super) struct IDWriteFontCollectionVtbl {
    pub(super) unknown: IUnknownVtbl,
    pub(super) get_font_family_count: unsafe extern "system" fn(*mut c_void) -> u32,
    pub(super) get_font_family:
        unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> Hresult,
    pub(super) find_family_name:
        unsafe extern "system" fn(*mut c_void, *const u16, *mut u32, *mut Bool) -> Hresult,
}

interface!(IDWriteFontCollection, IDWriteFontCollectionVtbl);

impl IDWriteFontCollection {
    /// How many families the collection holds.
    pub(super) unsafe fn family_count(&self) -> u32 {
        // SAFETY: the object is live.
        unsafe { (self.vtbl().get_font_family_count)(self.this()) }
    }

    /// The family at `index`, written to `out`.
    pub(super) unsafe fn family(&self, index: u32, out: *mut *mut IDWriteFontFamily) -> Hresult {
        // SAFETY: the object is live; `out` takes one pointer.
        unsafe { (self.vtbl().get_font_family)(self.this(), index, out.cast()) }
    }

    /// The index of the family `name` (NUL-terminated UTF-16) names, and whether it exists.
    pub(super) unsafe fn find_family_name(
        &self,
        name: *const u16,
        index: *mut u32,
        exists: *mut Bool,
    ) -> Hresult {
        // SAFETY: the object is live; `name` ends in a NUL and the outputs are valid.
        unsafe { (self.vtbl().find_family_name)(self.this(), name, index, exists) }
    }
}

#[repr(C)]
pub(super) struct IDWriteFontFamilyVtbl {
    pub(super) unknown: IUnknownVtbl,
    pub(super) _font_list: [Slot; 3],
    pub(super) get_family_names:
        unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> Hresult,
    pub(super) get_first_matching_font:
        unsafe extern "system" fn(*mut c_void, u32, u32, u32, *mut *mut c_void) -> Hresult,
}

interface!(IDWriteFontFamily, IDWriteFontFamilyVtbl);

impl IDWriteFontFamily {
    /// The family's names, written to `out`.
    pub(super) unsafe fn family_names(&self, out: *mut *mut IDWriteLocalizedStrings) -> Hresult {
        // SAFETY: the object is live; `out` takes one pointer.
        unsafe { (self.vtbl().get_family_names)(self.this(), out.cast()) }
    }

    /// The font closest to `weight`, `stretch` and `style`, written to `out`.
    pub(super) unsafe fn first_matching_font(
        &self,
        weight: u32,
        stretch: u32,
        style: u32,
        out: *mut *mut IDWriteFont,
    ) -> Hresult {
        // SAFETY: the object is live; `out` takes one pointer.
        unsafe {
            (self.vtbl().get_first_matching_font)(self.this(), weight, stretch, style, out.cast())
        }
    }
}

#[repr(C)]
pub(super) struct IDWriteFontVtbl {
    pub(super) unknown: IUnknownVtbl,
    pub(super) _font: [Slot; 10],
    pub(super) create_font_face:
        unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> Hresult,
}

interface!(IDWriteFont, IDWriteFontVtbl);

impl IDWriteFont {
    /// The face of this font, written to `out`.
    pub(super) unsafe fn create_font_face(&self, out: *mut *mut IDWriteFontFace) -> Hresult {
        // SAFETY: the object is live; `out` takes one pointer.
        unsafe { (self.vtbl().create_font_face)(self.this(), out.cast()) }
    }
}

#[repr(C)]
pub(super) struct IDWriteFontFaceVtbl {
    pub(super) unknown: IUnknownVtbl,
    pub(super) _type: Slot,
    pub(super) get_files:
        unsafe extern "system" fn(*mut c_void, *mut u32, *mut *mut c_void) -> Hresult,
    pub(super) get_index: unsafe extern "system" fn(*mut c_void) -> u32,
    pub(super) _simulations: [Slot; 2],
    pub(super) get_metrics: unsafe extern "system" fn(*mut c_void, *mut FontMetrics),
    pub(super) _counts: [Slot; 2],
    pub(super) get_glyph_indices:
        unsafe extern "system" fn(*mut c_void, *const u32, u32, *mut u16) -> Hresult,
    pub(super) try_get_font_table: unsafe extern "system" fn(
        *mut c_void,
        u32,
        *mut *const c_void,
        *mut u32,
        *mut *mut c_void,
        *mut Bool,
    ) -> Hresult,
    pub(super) release_font_table: unsafe extern "system" fn(*mut c_void, *mut c_void),
}

interface!(IDWriteFontFace, IDWriteFontFaceVtbl);

impl Interface for IDWriteFontFace {
    const IID: Guid = guid(
        0x5f49_804d,
        0x7024,
        0x4d43,
        [0xbf, 0xa9, 0xd2, 0x59, 0x84, 0xf5, 0x38, 0x49],
    );
}

impl IDWriteFontFace {
    /// The count of font files this face is made of, written to `count`, and the files to `files`,
    /// which holds that many pointers.
    pub(super) unsafe fn files(
        &self,
        count: *mut u32,
        files: *mut *mut IDWriteFontFile,
    ) -> Hresult {
        // SAFETY: the object is live; `files` holds `*count` pointers.
        unsafe { (self.vtbl().get_files)(self.this(), count, files.cast()) }
    }

    /// The face's index within its font file.
    pub(super) unsafe fn index(&self) -> u32 {
        // SAFETY: the object is live.
        unsafe { (self.vtbl().get_index)(self.this()) }
    }

    /// The face's metrics, written to `out`.
    pub(super) unsafe fn metrics(&self, out: *mut FontMetrics) {
        // SAFETY: the object is live; `out` is valid for one `FontMetrics`.
        unsafe { (self.vtbl().get_metrics)(self.this(), out) };
    }

    /// The glyph for each of `count` code points at `code_points`, written to `glyphs`.
    pub(super) unsafe fn glyph_indices(
        &self,
        code_points: *const u32,
        count: u32,
        glyphs: *mut u16,
    ) -> Hresult {
        // SAFETY: the object is live; both arrays hold `count` entries.
        unsafe { (self.vtbl().get_glyph_indices)(self.this(), code_points, count, glyphs) }
    }

    /// Whether the face has the OpenType table `tag`.
    pub(super) fn has_table(&self, tag: [u8; 4]) -> bool {
        let (mut data, mut size, mut context, mut exists) = (null(), 0, null_mut(), 0);
        // SAFETY: the object is live and the outputs are valid; the table is not read.
        let found = unsafe {
            (self.vtbl().try_get_font_table)(
                self.this(),
                u32::from_le_bytes(tag),
                &raw mut data,
                &raw mut size,
                &raw mut context,
                &raw mut exists,
            )
        };
        if succeeded(found) && exists != 0 {
            // SAFETY: `context` came from the lookup above and is released once.
            unsafe { (self.vtbl().release_font_table)(self.this(), context) };
            return true;
        }
        false
    }
}

#[repr(C)]
pub(super) struct IDWriteFontFace5Vtbl {
    pub(super) unknown: IUnknownVtbl,
    pub(super) _face_chain: [Slot; 50],
    pub(super) get_font_axis_value_count: unsafe extern "system" fn(*mut c_void) -> u32,
    pub(super) get_font_axis_values:
        unsafe extern "system" fn(*mut c_void, *mut AxisValue, u32) -> Hresult,
    pub(super) _has_variations: Slot,
    pub(super) get_font_resource:
        unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> Hresult,
}

interface!(IDWriteFontFace5, IDWriteFontFace5Vtbl);

impl Interface for IDWriteFontFace5 {
    const IID: Guid = guid(
        0x98ef_f3a5,
        0xb667,
        0x479a,
        [0xb1, 0x45, 0xe2, 0xfa, 0x5b, 0x9f, 0xdc, 0x29],
    );
}

impl IDWriteFontFace5 {
    /// How many axes the face has, zero when it is not a variable font.
    pub(super) unsafe fn axis_value_count(&self) -> u32 {
        // SAFETY: the object is live.
        unsafe { (self.vtbl().get_font_axis_value_count)(self.this()) }
    }

    /// The face's axis values, written to `values`, which holds `count` of them.
    pub(super) unsafe fn axis_values(&self, values: *mut AxisValue, count: u32) -> Hresult {
        // SAFETY: the object is live; `values` holds `count` entries.
        unsafe { (self.vtbl().get_font_axis_values)(self.this(), values, count) }
    }

    /// The font resource this face was made from, written to `out`.
    pub(super) unsafe fn font_resource(&self, out: *mut *mut IDWriteFontResource) -> Hresult {
        // SAFETY: the object is live; `out` takes one pointer.
        unsafe { (self.vtbl().get_font_resource)(self.this(), out.cast()) }
    }
}

#[repr(C)]
pub(super) struct IDWriteFontResourceVtbl {
    pub(super) unknown: IUnknownVtbl,
    pub(super) _resource: [Slot; 10],
    pub(super) create_font_face: unsafe extern "system" fn(
        *mut c_void,
        u32,
        *const AxisValue,
        u32,
        *mut *mut c_void,
    ) -> Hresult,
}

interface!(IDWriteFontResource, IDWriteFontResourceVtbl);

impl IDWriteFontResource {
    /// A face of this resource at the `count` axis values at `axes`, written to `out`.
    pub(super) unsafe fn create_font_face(
        &self,
        axes: *const AxisValue,
        count: u32,
        out: *mut *mut IDWriteFontFace5,
    ) -> Hresult {
        // SAFETY: the object is live; `axes` holds `count` values, alive for the call.
        unsafe {
            (self.vtbl().create_font_face)(
                self.this(),
                FONT_SIMULATIONS_NONE,
                axes,
                count,
                out.cast(),
            )
        }
    }
}

#[repr(C)]
pub(super) struct IDWriteFontFileVtbl {
    pub(super) unknown: IUnknownVtbl,
    pub(super) get_reference_key:
        unsafe extern "system" fn(*mut c_void, *mut *const c_void, *mut u32) -> Hresult,
    pub(super) get_loader: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> Hresult,
    pub(super) analyze:
        unsafe extern "system" fn(*mut c_void, *mut Bool, *mut u32, *mut u32, *mut u32) -> Hresult,
}

interface!(IDWriteFontFile, IDWriteFontFileVtbl);

impl IDWriteFontFile {
    /// The key the file's loader knows it by, and its size, written to `key` and `size`.
    pub(super) unsafe fn reference_key(&self, key: *mut *const c_void, size: *mut u32) -> Hresult {
        // SAFETY: the object is live; the outputs are valid.
        unsafe { (self.vtbl().get_reference_key)(self.this(), key, size) }
    }

    /// The loader that reads the file, written to `out`.
    pub(super) unsafe fn loader(&self, out: *mut *mut IDWriteFontFileLoader) -> Hresult {
        // SAFETY: the object is live; `out` takes one pointer.
        unsafe { (self.vtbl().get_loader)(self.this(), out.cast()) }
    }

    /// Whether DirectWrite supports the file, and its type, face type and face count.
    pub(super) unsafe fn analyze(
        &self,
        supported: *mut Bool,
        file_type: *mut u32,
        face_type: *mut u32,
        faces: *mut u32,
    ) -> Hresult {
        // SAFETY: the object is live; the outputs are valid.
        unsafe { (self.vtbl().analyze)(self.this(), supported, file_type, face_type, faces) }
    }
}

#[repr(C)]
pub(super) struct IDWriteFontFileLoaderVtbl {
    pub(super) unknown: IUnknownVtbl,
    pub(super) create_stream_from_key:
        unsafe extern "system" fn(*mut c_void, *const c_void, u32, *mut *mut c_void) -> Hresult,
}

interface!(IDWriteFontFileLoader, IDWriteFontFileLoaderVtbl);

impl Interface for IDWriteFontFileLoader {
    const IID: Guid = guid(
        0x727c_ad4e,
        0xd6af,
        0x4c9e,
        [0x8a, 0x08, 0xd6, 0x95, 0xb1, 0x1c, 0xaa, 0x49],
    );
}

impl IDWriteFontFileLoader {
    /// A stream over the file `key` names, written to `out`.
    pub(super) unsafe fn create_stream_from_key(
        &self,
        key: *const c_void,
        key_size: u32,
        out: *mut *mut IDWriteFontFileStream,
    ) -> Hresult {
        // SAFETY: the object is live; `key` holds `key_size` bytes and `out` takes one pointer.
        unsafe { (self.vtbl().create_stream_from_key)(self.this(), key, key_size, out.cast()) }
    }
}

#[repr(C)]
pub(super) struct IDWriteLocalFontFileLoaderVtbl {
    pub(super) parent: IDWriteFontFileLoaderVtbl,
    pub(super) get_file_path_length_from_key:
        unsafe extern "system" fn(*mut c_void, *const c_void, u32, *mut u32) -> Hresult,
    pub(super) get_file_path_from_key:
        unsafe extern "system" fn(*mut c_void, *const c_void, u32, *mut u16, u32) -> Hresult,
}

interface!(IDWriteLocalFontFileLoader, IDWriteLocalFontFileLoaderVtbl);

impl Interface for IDWriteLocalFontFileLoader {
    const IID: Guid = guid(
        0xb2d9_f3ec,
        0xc9fe,
        0x4a11,
        [0xa2, 0xec, 0xd8, 0x62, 0x08, 0xf7, 0xc0, 0xa2],
    );
}

impl IDWriteLocalFontFileLoader {
    /// The length of the path `key` names, written to `length`.
    pub(super) unsafe fn file_path_length(
        &self,
        key: *const c_void,
        key_size: u32,
        length: *mut u32,
    ) -> Hresult {
        // SAFETY: the object is live; `key` holds `key_size` bytes of this loader's keys.
        unsafe { (self.vtbl().get_file_path_length_from_key)(self.this(), key, key_size, length) }
    }

    /// The path `key` names, written to `path`, which holds `size` characters with the NUL.
    pub(super) unsafe fn file_path(
        &self,
        key: *const c_void,
        key_size: u32,
        path: *mut u16,
        size: u32,
    ) -> Hresult {
        // SAFETY: the object is live; `path` holds `size` characters.
        unsafe { (self.vtbl().get_file_path_from_key)(self.this(), key, key_size, path, size) }
    }
}

#[repr(C)]
pub(super) struct IDWriteFontFileStreamVtbl {
    pub(super) unknown: IUnknownVtbl,
    pub(super) read_file_fragment: unsafe extern "system" fn(
        *mut c_void,
        *mut *const c_void,
        u64,
        u64,
        *mut *mut c_void,
    ) -> Hresult,
    pub(super) release_file_fragment: unsafe extern "system" fn(*mut c_void, *mut c_void),
    pub(super) get_file_size: unsafe extern "system" fn(*mut c_void, *mut u64) -> Hresult,
    pub(super) get_last_write_time: unsafe extern "system" fn(*mut c_void, *mut u64) -> Hresult,
}

interface!(IDWriteFontFileStream, IDWriteFontFileStreamVtbl);

impl Interface for IDWriteFontFileStream {
    const IID: Guid = guid(
        0x6d48_65fe,
        0x0ab8,
        0x4d91,
        [0x8f, 0x62, 0x5d, 0xd6, 0xbe, 0x34, 0xa3, 0xe0],
    );
}

impl IDWriteFontFileStream {
    /// `size` bytes at `offset`, as a pointer written to `start` and a context to release.
    pub(super) unsafe fn read_file_fragment(
        &self,
        start: *mut *const c_void,
        offset: u64,
        size: u64,
        context: *mut *mut c_void,
    ) -> Hresult {
        // SAFETY: the object is live; the outputs are valid.
        unsafe { (self.vtbl().read_file_fragment)(self.this(), start, offset, size, context) }
    }

    /// Gives back a fragment `read_file_fragment` returned.
    pub(super) unsafe fn release_file_fragment(&self, context: *mut c_void) {
        // SAFETY: the object is live; `context` came from `read_file_fragment` and is released once.
        unsafe { (self.vtbl().release_file_fragment)(self.this(), context) };
    }

    /// The file's size, written to `size`.
    pub(super) unsafe fn file_size(&self, size: *mut u64) -> Hresult {
        // SAFETY: the object is live; `size` is valid.
        unsafe { (self.vtbl().get_file_size)(self.this(), size) }
    }
}

#[repr(C)]
pub(super) struct IDWriteLocalizedStringsVtbl {
    pub(super) unknown: IUnknownVtbl,
    pub(super) _count: Slot,
    pub(super) find_locale_name:
        unsafe extern "system" fn(*mut c_void, *const u16, *mut u32, *mut Bool) -> Hresult,
    pub(super) _locale: [Slot; 2],
    pub(super) get_string_length: unsafe extern "system" fn(*mut c_void, u32, *mut u32) -> Hresult,
    pub(super) get_string: unsafe extern "system" fn(*mut c_void, u32, *mut u16, u32) -> Hresult,
}

interface!(IDWriteLocalizedStrings, IDWriteLocalizedStringsVtbl);

impl IDWriteLocalizedStrings {
    /// The index of `locale` (NUL-terminated UTF-16), and whether it exists.
    pub(super) unsafe fn find_locale_name(
        &self,
        locale: *const u16,
        index: *mut u32,
        exists: *mut Bool,
    ) -> Hresult {
        // SAFETY: the object is live; `locale` ends in a NUL and the outputs are valid.
        unsafe { (self.vtbl().find_locale_name)(self.this(), locale, index, exists) }
    }

    /// The length of string `index`, without its NUL, written to `length`.
    pub(super) unsafe fn string_length(&self, index: u32, length: *mut u32) -> Hresult {
        // SAFETY: the object is live; `length` is valid.
        unsafe { (self.vtbl().get_string_length)(self.this(), index, length) }
    }

    /// String `index` written to `buffer`, which holds `size` characters with the NUL.
    pub(super) unsafe fn string(&self, index: u32, buffer: *mut u16, size: u32) -> Hresult {
        // SAFETY: the object is live; `buffer` holds `size` characters.
        unsafe { (self.vtbl().get_string)(self.this(), index, buffer, size) }
    }
}

#[repr(C)]
pub(super) struct IDWriteGlyphRunAnalysisVtbl {
    pub(super) unknown: IUnknownVtbl,
    pub(super) get_alpha_texture_bounds:
        unsafe extern "system" fn(*mut c_void, u32, *mut Rect) -> Hresult,
    pub(super) create_alpha_texture:
        unsafe extern "system" fn(*mut c_void, u32, *const Rect, *mut u8, u32) -> Hresult,
}

interface!(IDWriteGlyphRunAnalysis, IDWriteGlyphRunAnalysisVtbl);

impl IDWriteGlyphRunAnalysis {
    /// The bounds of the alpha texture of `texture_type`, written to `bounds`.
    pub(super) unsafe fn alpha_texture_bounds(
        &self,
        texture_type: u32,
        bounds: *mut Rect,
    ) -> Hresult {
        // SAFETY: the object is live; `bounds` is valid.
        unsafe { (self.vtbl().get_alpha_texture_bounds)(self.this(), texture_type, bounds) }
    }

    /// The alpha texture of `texture_type` within `bounds`, written to `buffer`, which holds `size` bytes.
    pub(super) unsafe fn alpha_texture(
        &self,
        texture_type: u32,
        bounds: *const Rect,
        buffer: *mut u8,
        size: u32,
    ) -> Hresult {
        // SAFETY: the object is live; `buffer` holds `size` bytes, enough for `bounds`.
        unsafe {
            (self.vtbl().create_alpha_texture)(self.this(), texture_type, bounds, buffer, size)
        }
    }
}

// Each used method sits at its slot in DirectWrite's layout: the offset of its field, in words, is
// the slot number that `dwrite.h` gives it, counted from the `IUnknown` slots at 0 to 2.
const WORD: usize = size_of::<usize>();
const _: () = {
    use core::mem::offset_of;
    assert!(offset_of!(IDWriteFactoryVtbl, get_system_font_collection) == 3 * WORD);
    assert!(offset_of!(IDWriteFactoryVtbl, create_custom_font_file_reference) == 8 * WORD);
    assert!(offset_of!(IDWriteFactoryVtbl, create_font_face) == 9 * WORD);
    assert!(offset_of!(IDWriteFactoryVtbl, register_font_file_loader) == 13 * WORD);
    assert!(offset_of!(IDWriteFactoryVtbl, create_glyph_run_analysis) == 23 * WORD);
    assert!(offset_of!(IDWriteFontCollectionVtbl, get_font_family_count) == 3 * WORD);
    assert!(offset_of!(IDWriteFontCollectionVtbl, get_font_family) == 4 * WORD);
    assert!(offset_of!(IDWriteFontCollectionVtbl, find_family_name) == 5 * WORD);
    assert!(offset_of!(IDWriteFontFamilyVtbl, get_family_names) == 6 * WORD);
    assert!(offset_of!(IDWriteFontFamilyVtbl, get_first_matching_font) == 7 * WORD);
    assert!(offset_of!(IDWriteFontVtbl, create_font_face) == 13 * WORD);
    assert!(offset_of!(IDWriteFontFaceVtbl, get_files) == 4 * WORD);
    assert!(offset_of!(IDWriteFontFaceVtbl, get_index) == 5 * WORD);
    assert!(offset_of!(IDWriteFontFaceVtbl, get_metrics) == 8 * WORD);
    assert!(offset_of!(IDWriteFontFaceVtbl, get_glyph_indices) == 11 * WORD);
    assert!(offset_of!(IDWriteFontFaceVtbl, try_get_font_table) == 12 * WORD);
    assert!(offset_of!(IDWriteFontFaceVtbl, release_font_table) == 13 * WORD);
    assert!(offset_of!(IDWriteFontFace5Vtbl, get_font_axis_value_count) == 53 * WORD);
    assert!(offset_of!(IDWriteFontFace5Vtbl, get_font_axis_values) == 54 * WORD);
    assert!(offset_of!(IDWriteFontFace5Vtbl, get_font_resource) == 56 * WORD);
    assert!(offset_of!(IDWriteFontResourceVtbl, create_font_face) == 13 * WORD);
    assert!(offset_of!(IDWriteFontFileVtbl, get_reference_key) == 3 * WORD);
    assert!(offset_of!(IDWriteFontFileVtbl, get_loader) == 4 * WORD);
    assert!(offset_of!(IDWriteFontFileVtbl, analyze) == 5 * WORD);
    assert!(offset_of!(IDWriteFontFileLoaderVtbl, create_stream_from_key) == 3 * WORD);
    assert!(
        offset_of!(
            IDWriteLocalFontFileLoaderVtbl,
            get_file_path_length_from_key
        ) == 4 * WORD
    );
    assert!(offset_of!(IDWriteLocalFontFileLoaderVtbl, get_file_path_from_key) == 5 * WORD);
    assert!(offset_of!(IDWriteFontFileStreamVtbl, read_file_fragment) == 3 * WORD);
    assert!(offset_of!(IDWriteFontFileStreamVtbl, release_file_fragment) == 4 * WORD);
    assert!(offset_of!(IDWriteFontFileStreamVtbl, get_file_size) == 5 * WORD);
    assert!(offset_of!(IDWriteFontFileStreamVtbl, get_last_write_time) == 6 * WORD);
    assert!(offset_of!(IDWriteLocalizedStringsVtbl, find_locale_name) == 4 * WORD);
    assert!(offset_of!(IDWriteLocalizedStringsVtbl, get_string_length) == 7 * WORD);
    assert!(offset_of!(IDWriteLocalizedStringsVtbl, get_string) == 8 * WORD);
    assert!(offset_of!(IDWriteGlyphRunAnalysisVtbl, get_alpha_texture_bounds) == 3 * WORD);
    assert!(offset_of!(IDWriteGlyphRunAnalysisVtbl, create_alpha_texture) == 4 * WORD);
};
