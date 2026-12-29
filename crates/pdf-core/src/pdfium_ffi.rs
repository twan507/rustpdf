use crate::types::{PdfError, PdfResult};
use libloading::Library;
use std::ffi::{c_char, c_double, c_float, c_int, c_long, c_uchar, c_uint, c_ulong, c_void};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

pub type FpdfDocument = *mut c_void;
pub type FpdfPage = *mut c_void;
pub type FpdfBitmap = *mut c_void;
pub type FpdfPageObject = *mut c_void;
pub type FpdfTextPage = *mut c_void;
pub type FpdfSchHandle = *mut c_void;
pub type FpdfFont = *mut c_void;
pub type FpdfBookmark = *mut c_void;
pub type FpdfDest = *mut c_void;
pub type FpdfXObject = *mut c_void;
pub type FpdfAnnotation = *mut c_void;
pub type FpdfPageObjectMark = *mut c_void;
pub type FpdfFormHandle = *mut c_void;
pub type FpdfSignature = *mut c_void;
pub type FpdfPathSegment = *mut c_void;
pub type FpdfBool = c_int;

pub const FPDF_ANNOT_WIDGET: c_int = 20;
pub const FPDF_FORMFIELD_SIGNATURE: c_int = 7;

#[repr(C)]
pub struct FpdfFormFillInfo {
    pub version: c_int,
    _callbacks: [usize; 64],
}

impl FpdfFormFillInfo {
    pub fn new() -> Self {
        Self {
            version: 2,
            _callbacks: [0usize; 64],
        }
    }
}

pub const FPDF_ANNOT: c_int = 0x01;
pub const FPDF_LCD_TEXT: c_int = 0x02;
pub const FPDF_GRAYSCALE: c_int = 0x08;
pub const FPDF_FORCEHALFTONE: c_int = 0x0400;
pub const FPDF_PRINTING: c_int = 0x800;

pub const FPDF_BITMAP_BGRX: c_int = 3;
pub const FPDF_BITMAP_BGRA: c_int = 4;

pub const FPDF_PAGEOBJ_TEXT: c_int = 1;
pub const FPDF_PAGEOBJ_PATH: c_int = 2;
pub const FPDF_PAGEOBJ_IMAGE: c_int = 3;
pub const FPDF_PAGEOBJ_SHADING: c_int = 4;
pub const FPDF_PAGEOBJ_FORM: c_int = 5;

pub const FPDF_FONT_TRUETYPE: c_int = 2;

pub const FPDF_FILLMODE_NONE: c_int = 0;
pub const FPDF_FILLMODE_ALTERNATE: c_int = 1;
pub const FPDF_FILLMODE_WINDING: c_int = 2;

pub const FLAT_NORMALDISPLAY: c_int = 0;
pub const FPDF_INCREMENTAL: c_ulong = 1;
pub const FPDF_NO_INCREMENTAL: c_ulong = 2;
pub const FPDF_REMOVE_SECURITY: c_ulong = 3;

pub const FPDF_ANNOT_TEXT: c_int = 1;
pub const FPDF_ANNOT_SQUARE: c_int = 5;
pub const FPDF_ANNOT_HIGHLIGHT: c_int = 9;
pub const FPDF_ANNOT_UNDERLINE: c_int = 10;
pub const FPDF_ANNOT_STAMP: c_int = 13;
pub const FPDF_ANNOT_INK: c_int = 15;
pub const FPDF_ANNOT_FLAG_PRINT: c_int = 4;
pub const FPDFANNOT_COLORTYPE_COLOR: c_int = 0;

pub const FPDF_TEXTRENDERMODE_INVISIBLE: c_int = 3;
pub const FPDF_TEXTRENDERMODE_CLIP: c_int = 7;

pub const FPDF_LINECAP_BUTT: c_int = 0;
pub const FPDF_LINECAP_ROUND: c_int = 1;
pub const FPDF_LINECAP_PROJECTING_SQUARE: c_int = 2;

pub const FPDF_LINEJOIN_MITER: c_int = 0;
pub const FPDF_LINEJOIN_ROUND: c_int = 1;
pub const FPDF_LINEJOIN_BEVEL: c_int = 2;

pub const FPDF_SEGMENT_UNKNOWN: c_int = -1;
pub const FPDF_SEGMENT_LINETO: c_int = 0;
pub const FPDF_SEGMENT_BEZIERTO: c_int = 1;
pub const FPDF_SEGMENT_MOVETO: c_int = 2;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct FpdfImageObjMetadata {
    pub width: c_uint,
    pub height: c_uint,
    pub horizontal_dpi: c_float,
    pub vertical_dpi: c_float,
    pub bits_per_pixel: c_uint,
    pub colorspace: c_int,
    pub marked_content_id: c_int,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct FsRectF {
    pub left: c_float,
    pub top: c_float,
    pub right: c_float,
    pub bottom: c_float,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct FsQuadPointsF {
    pub x1: c_float,
    pub y1: c_float,
    pub x2: c_float,
    pub y2: c_float,
    pub x3: c_float,
    pub y3: c_float,
    pub x4: c_float,
    pub y4: c_float,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct FsPointF {
    pub x: c_float,
    pub y: c_float,
}

#[repr(C)]
pub struct FpdfFileAccess {
    pub file_len: c_ulong,
    pub get_block: unsafe extern "C" fn(*mut c_void, c_ulong, *mut u8, c_ulong) -> c_int,
    pub param: *mut c_void,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct FsMatrix {
    pub a: c_float,
    pub b: c_float,
    pub c: c_float,
    pub d: c_float,
    pub e: c_float,
    pub f: c_float,
}

#[repr(C)]
pub struct FpdfFileWrite {
    pub version: c_int,
    pub write_block: unsafe extern "C" fn(*mut FpdfFileWrite, *const c_void, c_ulong) -> c_int,
}

#[repr(C)]
pub struct VecFileWriter {
    pub header: FpdfFileWrite,
    pub buffer: Vec<u8>,
}

impl VecFileWriter {
    pub fn new() -> Self {
        Self {
            header: FpdfFileWrite {
                version: 1,
                write_block: Self::write_cb,
            },
            buffer: Vec::with_capacity(64 * 1024),
        }
    }

    unsafe extern "C" fn write_cb(
        p_this: *mut FpdfFileWrite,
        p_data: *const c_void,
        size: c_ulong,
    ) -> c_int {
        if p_this.is_null() || p_data.is_null() || size == 0 {
            return 1;
        }
        let writer = &mut *(p_this as *mut VecFileWriter);
        let slice = std::slice::from_raw_parts(p_data as *const u8, size as usize);
        writer.buffer.extend_from_slice(slice);
        1
    }
}

pub struct PdfiumApi {
    _lib: Library,
    pub fpdf_init_library: unsafe extern "C" fn(),
    pub fpdf_load_mem_document:
        unsafe extern "C" fn(*const c_void, c_int, *const c_char) -> FpdfDocument,
    pub fpdf_create_new_document: unsafe extern "C" fn() -> FpdfDocument,
    pub fpdf_close_document: unsafe extern "C" fn(FpdfDocument),
    pub fpdf_get_page_count: unsafe extern "C" fn(FpdfDocument) -> c_int,
    pub fpdf_load_page: unsafe extern "C" fn(FpdfDocument, c_int) -> FpdfPage,
    pub fpdf_close_page: unsafe extern "C" fn(FpdfPage),
    pub fpdf_get_page_width: unsafe extern "C" fn(FpdfPage) -> c_double,
    pub fpdf_get_page_height: unsafe extern "C" fn(FpdfPage) -> c_double,
    pub fpdf_save_as_copy:
        unsafe extern "C" fn(FpdfDocument, *mut FpdfFileWrite, c_ulong) -> FpdfBool,
    pub fpdf_get_last_error: unsafe extern "C" fn() -> c_ulong,

    pub fpdf_page_new:
        unsafe extern "C" fn(FpdfDocument, c_int, c_double, c_double) -> FpdfPage,
    pub fpdf_page_delete: unsafe extern "C" fn(FpdfDocument, c_int),
    pub fpdf_page_get_media_box: unsafe extern "C" fn(
        FpdfPage,
        *mut c_float,
        *mut c_float,
        *mut c_float,
        *mut c_float,
    ) -> FpdfBool,
    pub fpdf_page_set_media_box:
        unsafe extern "C" fn(FpdfPage, c_float, c_float, c_float, c_float),
    pub fpdf_page_get_crop_box: unsafe extern "C" fn(
        FpdfPage,
        *mut c_float,
        *mut c_float,
        *mut c_float,
        *mut c_float,
    ) -> FpdfBool,
    pub fpdf_page_set_crop_box:
        unsafe extern "C" fn(FpdfPage, c_float, c_float, c_float, c_float),
    pub fpdf_page_get_rotation: unsafe extern "C" fn(FpdfPage) -> c_int,
    pub fpdf_page_set_rotation: unsafe extern "C" fn(FpdfPage, c_int),
    pub fpdf_page_generate_content: unsafe extern "C" fn(FpdfPage) -> FpdfBool,
    pub fpdf_page_flatten: unsafe extern "C" fn(FpdfPage, c_int) -> c_int,

    pub fpdf_bitmap_create_ex:
        unsafe extern "C" fn(c_int, c_int, c_int, *mut c_void, c_int) -> FpdfBitmap,
    pub fpdf_bitmap_fill_rect:
        unsafe extern "C" fn(FpdfBitmap, c_int, c_int, c_int, c_int, c_ulong) -> FpdfBool,
    pub fpdf_render_page_bitmap:
        unsafe extern "C" fn(FpdfBitmap, FpdfPage, c_int, c_int, c_int, c_int, c_int, c_int),
    pub fpdf_bitmap_destroy: unsafe extern "C" fn(FpdfBitmap),

    pub fpdf_page_count_objects: unsafe extern "C" fn(FpdfPage) -> c_int,
    pub fpdf_page_get_object: unsafe extern "C" fn(FpdfPage, c_int) -> FpdfPageObject,
    pub fpdf_page_obj_get_type: unsafe extern "C" fn(FpdfPageObject) -> c_int,
    pub fpdf_page_obj_get_bounds: unsafe extern "C" fn(
        FpdfPageObject,
        *mut c_float,
        *mut c_float,
        *mut c_float,
        *mut c_float,
    ) -> FpdfBool,
    pub fpdf_page_obj_get_matrix:
        unsafe extern "C" fn(FpdfPageObject, *mut FsMatrix) -> FpdfBool,
    pub fpdf_page_obj_set_matrix:
        unsafe extern "C" fn(FpdfPageObject, *const FsMatrix) -> FpdfBool,
    pub fpdf_page_obj_transform: unsafe extern "C" fn(
        FpdfPageObject,
        c_double,
        c_double,
        c_double,
        c_double,
        c_double,
        c_double,
    ),
    pub fpdf_page_obj_get_fill_color: unsafe extern "C" fn(
        FpdfPageObject,
        *mut c_uint,
        *mut c_uint,
        *mut c_uint,
        *mut c_uint,
    ) -> FpdfBool,
    pub fpdf_page_obj_set_fill_color:
        unsafe extern "C" fn(FpdfPageObject, c_uint, c_uint, c_uint, c_uint) -> FpdfBool,
    pub fpdf_page_obj_get_stroke_color: unsafe extern "C" fn(
        FpdfPageObject,
        *mut c_uint,
        *mut c_uint,
        *mut c_uint,
        *mut c_uint,
    ) -> FpdfBool,
    pub fpdf_page_obj_set_stroke_color:
        unsafe extern "C" fn(FpdfPageObject, c_uint, c_uint, c_uint, c_uint) -> FpdfBool,
    pub fpdf_page_obj_get_stroke_width:
        unsafe extern "C" fn(FpdfPageObject, *mut c_float) -> FpdfBool,
    pub fpdf_page_obj_set_stroke_width:
        unsafe extern "C" fn(FpdfPageObject, c_float) -> FpdfBool,
    pub fpdf_page_remove_object: unsafe extern "C" fn(FpdfPage, FpdfPageObject) -> FpdfBool,
    pub fpdf_page_insert_object: unsafe extern "C" fn(FpdfPage, FpdfPageObject),
    pub fpdf_page_insert_object_at_index:
        unsafe extern "C" fn(FpdfPage, FpdfPageObject, usize) -> FpdfBool,
    pub fpdf_page_obj_destroy: unsafe extern "C" fn(FpdfPageObject),

    pub fpdf_page_obj_new_image_obj: unsafe extern "C" fn(FpdfDocument) -> FpdfPageObject,
    pub fpdf_image_obj_set_bitmap: unsafe extern "C" fn(
        *mut FpdfPage,
        c_int,
        FpdfPageObject,
        FpdfBitmap,
    ) -> FpdfBool,
    pub fpdf_image_obj_set_matrix: unsafe extern "C" fn(
        FpdfPageObject,
        c_double,
        c_double,
        c_double,
        c_double,
        c_double,
        c_double,
    ) -> FpdfBool,

    pub fpdf_page_obj_create_new_rect:
        unsafe extern "C" fn(c_float, c_float, c_float, c_float) -> FpdfPageObject,
    pub fpdf_page_obj_create_new_path: unsafe extern "C" fn(c_float, c_float) -> FpdfPageObject,
    pub fpdf_path_move_to: unsafe extern "C" fn(FpdfPageObject, c_float, c_float) -> FpdfBool,
    pub fpdf_path_line_to: unsafe extern "C" fn(FpdfPageObject, c_float, c_float) -> FpdfBool,
    pub fpdf_path_set_draw_mode:
        unsafe extern "C" fn(FpdfPageObject, c_int, FpdfBool) -> FpdfBool,
    pub fpdf_path_get_draw_mode:
        unsafe extern "C" fn(FpdfPageObject, *mut c_int, *mut FpdfBool) -> FpdfBool,
    pub fpdf_page_obj_set_dash_array:
        unsafe extern "C" fn(FpdfPageObject, *const c_float, usize, c_float) -> FpdfBool,
    pub fpdf_page_obj_add_mark:
        unsafe extern "C" fn(FpdfPageObject, *const c_char) -> FpdfPageObjectMark,
    pub fpdf_page_obj_count_marks: unsafe extern "C" fn(FpdfPageObject) -> c_int,
    pub fpdf_page_obj_get_mark:
        unsafe extern "C" fn(FpdfPageObject, c_ulong) -> FpdfPageObjectMark,
    pub fpdf_page_obj_remove_mark:
        unsafe extern "C" fn(FpdfPageObject, FpdfPageObjectMark) -> FpdfBool,
    pub fpdf_page_obj_mark_get_name: unsafe extern "C" fn(
        FpdfPageObjectMark,
        *mut c_void,
        c_ulong,
        *mut c_ulong,
    ) -> FpdfBool,
    pub fpdf_page_obj_mark_set_string_param: unsafe extern "C" fn(
        FpdfDocument,
        FpdfPageObject,
        FpdfPageObjectMark,
        *const c_char,
        *const c_char,
    ) -> FpdfBool,
    pub fpdf_page_obj_mark_get_param_string_value: unsafe extern "C" fn(
        FpdfPageObjectMark,
        *const c_char,
        *mut c_void,
        c_ulong,
        *mut c_ulong,
    ) -> FpdfBool,
    pub fpdf_page_obj_mark_get_param_int_value:
        Option<unsafe extern "C" fn(FpdfPageObjectMark, *const c_char, *mut c_int) -> FpdfBool>,
    pub fpdf_page_obj_mark_remove_param: Option<
        unsafe extern "C" fn(FpdfPageObject, FpdfPageObjectMark, *const c_char) -> FpdfBool,
    >,

    pub fpdf_text_load_page: unsafe extern "C" fn(FpdfPage) -> FpdfTextPage,
    pub fpdf_text_close_page: unsafe extern "C" fn(FpdfTextPage),
    pub fpdf_text_count_chars: unsafe extern "C" fn(FpdfTextPage) -> c_int,
    pub fpdf_text_get_unicode: unsafe extern "C" fn(FpdfTextPage, c_int) -> c_uint,
    pub fpdf_text_get_char_angle: unsafe extern "C" fn(FpdfTextPage, c_int) -> c_float,
    pub fpdf_text_find_start:
        unsafe extern "C" fn(FpdfTextPage, *const u16, c_ulong, c_int) -> FpdfSchHandle,
    pub fpdf_text_find_next: unsafe extern "C" fn(FpdfSchHandle) -> FpdfBool,
    pub fpdf_text_get_sch_result_index: unsafe extern "C" fn(FpdfSchHandle) -> c_int,
    pub fpdf_text_get_sch_count: unsafe extern "C" fn(FpdfSchHandle) -> c_int,
    pub fpdf_text_count_rects: unsafe extern "C" fn(FpdfTextPage, c_int, c_int) -> c_int,
    pub fpdf_text_get_rect: unsafe extern "C" fn(
        FpdfTextPage,
        c_int,
        *mut c_double,
        *mut c_double,
        *mut c_double,
        *mut c_double,
    ) -> FpdfBool,
    pub fpdf_text_find_close: unsafe extern "C" fn(FpdfSchHandle),

    pub fpdf_text_obj_get_text:
        unsafe extern "C" fn(FpdfPageObject, FpdfTextPage, *mut u16, c_ulong) -> c_ulong,
    pub fpdf_text_obj_get_font: unsafe extern "C" fn(FpdfPageObject) -> FpdfFont,
    pub fpdf_text_obj_get_font_size:
        unsafe extern "C" fn(FpdfPageObject, *mut c_float) -> FpdfBool,
    pub fpdf_text_obj_get_text_render_mode: unsafe extern "C" fn(FpdfPageObject) -> c_int,
    pub fpdf_text_obj_set_text_render_mode:
        unsafe extern "C" fn(FpdfPageObject, c_int) -> FpdfBool,
    pub fpdf_text_load_font: unsafe extern "C" fn(
        FpdfDocument,
        *const u8,
        c_uint,
        c_int,
        FpdfBool,
    ) -> FpdfFont,
    pub fpdf_text_load_cid_type2_font: unsafe extern "C" fn(
        FpdfDocument,
        *const u8,
        c_uint,
        *const c_char,
        *const u8,
        c_uint,
    ) -> FpdfFont,
    pub fpdf_text_load_standard_font:
        unsafe extern "C" fn(FpdfDocument, *const c_char) -> FpdfFont,
    pub fpdf_font_close: unsafe extern "C" fn(FpdfFont),
    pub fpdf_font_get_base_font_name:
        unsafe extern "C" fn(FpdfFont, *mut c_char, usize) -> usize,
    pub fpdf_page_obj_create_text_obj:
        unsafe extern "C" fn(FpdfDocument, FpdfFont, c_float) -> FpdfPageObject,
    pub fpdf_text_set_text: unsafe extern "C" fn(FpdfPageObject, *const u16) -> FpdfBool,
    pub fpdf_text_set_charcodes: unsafe extern "C" fn(FpdfPageObject, *const u32, usize) -> FpdfBool,

    pub fpdf_bookmark_get_first_child:
        unsafe extern "C" fn(FpdfDocument, FpdfBookmark) -> FpdfBookmark,
    pub fpdf_bookmark_get_next_sibling:
        unsafe extern "C" fn(FpdfDocument, FpdfBookmark) -> FpdfBookmark,
    pub fpdf_bookmark_get_title:
        unsafe extern "C" fn(FpdfBookmark, *mut c_void, c_ulong) -> c_ulong,
    pub fpdf_bookmark_get_dest:
        unsafe extern "C" fn(FpdfDocument, FpdfBookmark) -> FpdfDest,
    pub fpdf_dest_get_dest_page_index:
        unsafe extern "C" fn(FpdfDocument, FpdfDest) -> c_int,

    pub fpdf_import_pages_by_index: unsafe extern "C" fn(
        FpdfDocument,
        FpdfDocument,
        *const c_int,
        c_ulong,
        c_int,
    ) -> FpdfBool,
    pub fpdf_move_pages:
        unsafe extern "C" fn(FpdfDocument, *const c_int, c_ulong, c_int) -> FpdfBool,
    pub fpdf_new_xobject_from_page:
        unsafe extern "C" fn(FpdfDocument, FpdfDocument, c_int) -> FpdfXObject,
    pub fpdf_new_form_object_from_xobject:
        unsafe extern "C" fn(FpdfXObject) -> FpdfPageObject,
    pub fpdf_close_xobject: unsafe extern "C" fn(FpdfXObject),

    pub fpdf_render_page:
        unsafe extern "C" fn(*mut c_void, FpdfPage, c_int, c_int, c_int, c_int, c_int, c_int),
    pub fpdf_get_meta_text:
        unsafe extern "C" fn(FpdfDocument, *const c_char, *mut c_void, c_ulong) -> c_ulong,
    pub fpdf_get_file_version: unsafe extern "C" fn(FpdfDocument, *mut c_int) -> FpdfBool,
    pub fpdf_get_security_handler_revision: Option<unsafe extern "C" fn(FpdfDocument) -> c_int>,
    pub fpdf_get_doc_permissions: Option<unsafe extern "C" fn(FpdfDocument) -> c_ulong>,
    pub fpdf_text_get_loose_char_box:
        unsafe extern "C" fn(FpdfTextPage, c_int, *mut FsRectF) -> FpdfBool,

    pub fpdf_page_create_annot: unsafe extern "C" fn(FpdfPage, c_int) -> FpdfAnnotation,
    pub fpdf_page_get_annot_count: unsafe extern "C" fn(FpdfPage) -> c_int,
    pub fpdf_page_get_annot: unsafe extern "C" fn(FpdfPage, c_int) -> FpdfAnnotation,
    pub fpdf_page_close_annot: unsafe extern "C" fn(FpdfAnnotation),
    pub fpdf_page_remove_annot: unsafe extern "C" fn(FpdfPage, c_int) -> FpdfBool,
    pub fpdf_annot_get_subtype: unsafe extern "C" fn(FpdfAnnotation) -> c_int,
    pub fpdf_annot_set_rect: unsafe extern "C" fn(FpdfAnnotation, *const FsRectF) -> FpdfBool,
    pub fpdf_annot_get_rect: unsafe extern "C" fn(FpdfAnnotation, *mut FsRectF) -> FpdfBool,
    pub fpdf_annot_set_color:
        unsafe extern "C" fn(FpdfAnnotation, c_int, c_uint, c_uint, c_uint, c_uint) -> FpdfBool,
    pub fpdf_annot_get_color: unsafe extern "C" fn(
        FpdfAnnotation,
        c_int,
        *mut c_uint,
        *mut c_uint,
        *mut c_uint,
        *mut c_uint,
    ) -> FpdfBool,
    pub fpdf_annot_set_border:
        unsafe extern "C" fn(FpdfAnnotation, c_float, c_float, c_float) -> FpdfBool,
    pub fpdf_annot_set_flags: unsafe extern "C" fn(FpdfAnnotation, c_int) -> FpdfBool,
    pub fpdf_annot_set_string_value:
        unsafe extern "C" fn(FpdfAnnotation, *const c_char, *const u16) -> FpdfBool,
    pub fpdf_annot_get_string_value:
        unsafe extern "C" fn(FpdfAnnotation, *const c_char, *mut u16, c_ulong) -> c_ulong,
    pub fpdf_annot_append_attachment_points:
        unsafe extern "C" fn(FpdfAnnotation, *const FsQuadPointsF) -> FpdfBool,
    pub fpdf_annot_add_ink_stroke:
        unsafe extern "C" fn(FpdfAnnotation, *const FsPointF, usize) -> c_int,
    pub fpdf_annot_remove_ink_list: Option<unsafe extern "C" fn(FpdfAnnotation) -> FpdfBool>,
    pub fpdf_annot_get_ink_list_count: Option<unsafe extern "C" fn(FpdfAnnotation) -> c_ulong>,
    pub fpdf_annot_get_ink_list_path:
        Option<unsafe extern "C" fn(FpdfAnnotation, c_ulong, *mut FsPointF, usize) -> usize>,
    pub fpdf_annot_get_object_count: unsafe extern "C" fn(FpdfAnnotation) -> c_int,
    pub fpdf_annot_get_object: unsafe extern "C" fn(FpdfAnnotation, c_int) -> FpdfPageObject,
    pub fpdf_annot_append_object:
        unsafe extern "C" fn(FpdfAnnotation, FpdfPageObject) -> FpdfBool,
    pub fpdf_path_close: unsafe extern "C" fn(FpdfPageObject) -> FpdfBool,

    pub fpdf_bitmap_get_format: unsafe extern "C" fn(FpdfBitmap) -> c_int,
    pub fpdf_bitmap_get_buffer: unsafe extern "C" fn(FpdfBitmap) -> *mut c_void,
    pub fpdf_bitmap_get_width: unsafe extern "C" fn(FpdfBitmap) -> c_int,
    pub fpdf_bitmap_get_height: unsafe extern "C" fn(FpdfBitmap) -> c_int,
    pub fpdf_bitmap_get_stride: unsafe extern "C" fn(FpdfBitmap) -> c_int,
    pub fpdf_image_obj_get_bitmap: unsafe extern "C" fn(FpdfPageObject) -> FpdfBitmap,
    pub fpdf_image_obj_get_rendered_bitmap:
        Option<unsafe extern "C" fn(FpdfDocument, FpdfPage, FpdfPageObject) -> FpdfBitmap>,
    pub fpdf_image_obj_get_image_metadata: Option<
        unsafe extern "C" fn(FpdfPageObject, FpdfPage, *mut FpdfImageObjMetadata) -> FpdfBool,
    >,
    pub fpdf_image_obj_get_image_pixel_size:
        unsafe extern "C" fn(FpdfPageObject, *mut c_uint, *mut c_uint) -> FpdfBool,
    pub fpdf_image_obj_get_image_data_raw:
        Option<unsafe extern "C" fn(FpdfPageObject, *mut c_void, c_ulong) -> c_ulong>,
    pub fpdf_image_obj_load_jpeg_file_inline: unsafe extern "C" fn(
        *mut FpdfPage,
        c_int,
        FpdfPageObject,
        *mut FpdfFileAccess,
    ) -> FpdfBool,

    // Form Fill Environment (required for rendering /Widget annotations including digital signatures)
    pub fpdf_doc_init_form_fill_environment:
        unsafe extern "C" fn(FpdfDocument, *mut FpdfFormFillInfo) -> FpdfFormHandle,
    pub fpdf_doc_exit_form_fill_environment: unsafe extern "C" fn(FpdfFormHandle),
    pub form_on_after_load_page: unsafe extern "C" fn(FpdfPage, FpdfFormHandle),
    pub form_on_before_close_page: unsafe extern "C" fn(FpdfPage, FpdfFormHandle),
    pub fpdf_ffl_draw: unsafe extern "C" fn(
        FpdfFormHandle,
        FpdfBitmap,
        FpdfPage,
        c_int,
        c_int,
        c_int,
        c_int,
        c_int,
        c_int,
    ),
    pub fpdf_set_form_field_highlight_alpha: Option<unsafe extern "C" fn(FpdfFormHandle, u8)>,
    pub fpdf_annot_get_form_field_type:
        Option<unsafe extern "C" fn(FpdfFormHandle, FpdfAnnotation) -> c_int>,
    pub fpdf_annot_get_form_field_name:
        Option<unsafe extern "C" fn(FpdfFormHandle, FpdfAnnotation, *mut u16, c_ulong) -> c_ulong>,

    // Native PDFium Digital Signature inspection APIs
    pub fpdf_get_signature_count: Option<unsafe extern "C" fn(FpdfDocument) -> c_int>,
    pub fpdf_get_signature_object:
        Option<unsafe extern "C" fn(FpdfDocument, c_int) -> FpdfSignature>,
    pub fpdf_signature_obj_get_contents:
        Option<unsafe extern "C" fn(FpdfSignature, *mut c_void, c_ulong) -> c_ulong>,
    pub fpdf_signature_obj_get_byte_range:
        Option<unsafe extern "C" fn(FpdfSignature, *mut c_int, c_ulong) -> c_ulong>,
    pub fpdf_signature_obj_get_sub_filter:
        Option<unsafe extern "C" fn(FpdfSignature, *mut c_char, c_ulong) -> c_ulong>,
    pub fpdf_signature_obj_get_reason:
        Option<unsafe extern "C" fn(FpdfSignature, *mut c_void, c_ulong) -> c_ulong>,
    pub fpdf_signature_obj_get_time:
        Option<unsafe extern "C" fn(FpdfSignature, *mut c_char, c_ulong) -> c_ulong>,
    pub fpdf_signature_obj_get_doc_mdp_permission:
        Option<unsafe extern "C" fn(FpdfSignature) -> c_uint>,

    // Extended PageObject, Path, Font, Form, and Text APIs
    pub fpdf_page_obj_get_rotated_bounds:
        Option<unsafe extern "C" fn(FpdfPageObject, *mut FsQuadPointsF) -> FpdfBool>,
    pub fpdf_page_obj_transform_clip_path: Option<
        unsafe extern "C" fn(
            FpdfPageObject,
            c_double,
            c_double,
            c_double,
            c_double,
            c_double,
            c_double,
        ),
    >,
    pub fpdf_page_obj_set_is_active:
        Option<unsafe extern "C" fn(FpdfPageObject, FpdfBool) -> FpdfBool>,
    pub fpdf_page_obj_get_dash_count: Option<unsafe extern "C" fn(FpdfPageObject) -> c_int>,
    pub fpdf_page_obj_get_dash_array:
        Option<unsafe extern "C" fn(FpdfPageObject, *mut c_float, usize) -> FpdfBool>,
    pub fpdf_page_obj_get_line_cap: Option<unsafe extern "C" fn(FpdfPageObject) -> c_int>,
    pub fpdf_page_obj_set_line_cap:
        Option<unsafe extern "C" fn(FpdfPageObject, c_int) -> FpdfBool>,
    pub fpdf_page_obj_get_line_join: Option<unsafe extern "C" fn(FpdfPageObject) -> c_int>,
    pub fpdf_page_obj_set_line_join:
        Option<unsafe extern "C" fn(FpdfPageObject, c_int) -> FpdfBool>,
    pub fpdf_page_obj_set_blend_mode:
        Option<unsafe extern "C" fn(FpdfPageObject, *const c_char)>,
    pub fpdf_page_obj_get_clip_path: Option<unsafe extern "C" fn(FpdfPageObject) -> *mut c_void>,
    pub fpdf_clip_path_count_paths: Option<unsafe extern "C" fn(*mut c_void) -> c_int>,
    pub fpdf_clip_path_count_path_segments:
        Option<unsafe extern "C" fn(*mut c_void, c_int) -> c_int>,
    pub fpdf_clip_path_get_path_segment:
        Option<unsafe extern "C" fn(*mut c_void, c_int, c_int) -> FpdfPathSegment>,
    pub fpdf_page_obj_has_transparency: Option<unsafe extern "C" fn(FpdfPageObject) -> FpdfBool>,
    pub fpdf_font_get_family_name:
        Option<unsafe extern "C" fn(FpdfFont, *mut c_char, usize) -> usize>,
    pub fpdf_font_get_weight: Option<unsafe extern "C" fn(FpdfFont) -> c_int>,
    pub fpdf_font_get_italic_angle: Option<unsafe extern "C" fn(FpdfFont, *mut c_int) -> FpdfBool>,
    pub fpdf_font_get_flags: Option<unsafe extern "C" fn(FpdfFont) -> c_int>,
    pub fpdf_font_get_ascent:
        Option<unsafe extern "C" fn(FpdfFont, c_float, *mut c_float) -> FpdfBool>,
    pub fpdf_font_get_descent:
        Option<unsafe extern "C" fn(FpdfFont, c_float, *mut c_float) -> FpdfBool>,
    pub fpdf_font_get_is_embedded: Option<unsafe extern "C" fn(FpdfFont) -> c_int>,
    pub fpdf_path_count_segments: Option<unsafe extern "C" fn(FpdfPageObject) -> c_int>,
    pub fpdf_path_get_path_segment:
        Option<unsafe extern "C" fn(FpdfPageObject, c_int) -> FpdfPathSegment>,
    pub fpdf_path_segment_get_point:
        Option<unsafe extern "C" fn(FpdfPathSegment, *mut c_float, *mut c_float) -> FpdfBool>,
    pub fpdf_path_segment_get_type: Option<unsafe extern "C" fn(FpdfPathSegment) -> c_int>,
    pub fpdf_path_segment_get_close: Option<unsafe extern "C" fn(FpdfPathSegment) -> FpdfBool>,
    pub fpdf_path_bezier_to: Option<
        unsafe extern "C" fn(
            FpdfPageObject,
            c_float,
            c_float,
            c_float,
            c_float,
            c_float,
            c_float,
        ) -> FpdfBool,
    >,
    pub fpdf_form_obj_count_objects: Option<unsafe extern "C" fn(FpdfPageObject) -> c_int>,
    pub fpdf_form_obj_get_object:
        Option<unsafe extern "C" fn(FpdfPageObject, c_ulong) -> FpdfPageObject>,
    pub fpdf_text_get_char_origin:
        Option<unsafe extern "C" fn(FpdfTextPage, c_int, *mut c_double, *mut c_double) -> FpdfBool>,
    pub fpdf_text_get_char_box: Option<
        unsafe extern "C" fn(
            FpdfTextPage,
            c_int,
            *mut c_double,
            *mut c_double,
            *mut c_double,
            *mut c_double,
        ) -> FpdfBool,
    >,
    pub fpdf_text_get_text_object:
        Option<unsafe extern "C" fn(FpdfTextPage, c_int) -> FpdfPageObject>,
}

// SAFETY: All PDFium calls are serialized by `PDFIUM_LOCK`.
unsafe impl Send for PdfiumApi {}
unsafe impl Sync for PdfiumApi {}

struct CachedReadDoc {
    doc_id: String,
    revision: u64,
    doc: OwnedDoc<'static>,
}

struct ReadCacheState {
    entries: Vec<CachedReadDoc>,
    closed_ids: std::collections::VecDeque<String>,
}

const MAX_READ_CACHE: usize = 6;
const MAX_CLOSED_IDS: usize = 512;

static PDFIUM_INSTANCE: OnceLock<Result<PdfiumApi, String>> = OnceLock::new();
static PDFIUM_LOCK: Mutex<ReadCacheState> = Mutex::new(ReadCacheState {
    entries: Vec::new(),
    closed_ids: std::collections::VecDeque::new(),
});

fn find_pdfium_path() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(explicit) = std::env::var("RUSTPDF_PDFIUM_PATH") {
        candidates.push(PathBuf::from(explicit));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("pdfium.dll"));
            candidates.push(dir.join("bin").join("pdfium.dll"));
            candidates.push(dir.join("resources").join("bin").join("pdfium.dll"));
            // Handle running from target/debug or target/release
            if let Some(p1) = dir.parent() {
                if let Some(p2) = p1.parent() {
                    candidates.push(p2.join("resources").join("bin").join("pdfium.dll"));
                }
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("pdfium.dll"));
        candidates.push(cwd.join("resources").join("bin").join("pdfium.dll"));
        candidates.push(cwd.join("..").join("resources").join("bin").join("pdfium.dll"));
        candidates.push(
            cwd.join("..")
                .join("..")
                .join("resources")
                .join("bin")
                .join("pdfium.dll"),
        );
    }
    candidates
}

macro_rules! load_sym {
    ($lib:expr, $name:literal) => {
        *$lib
            .get($name)
            .map_err(|e| format!("Missing symbol {}: {}", String::from_utf8_lossy($name), e))?
    };
}

impl PdfiumApi {
    fn load() -> Result<Self, String> {
        let candidates = find_pdfium_path();
        let chosen = candidates
            .iter()
            .find(|p| p.is_file())
            .cloned()
            .ok_or_else(|| {
                format!(
                    "pdfium.dll not found. Checked: {:?}",
                    candidates
                )
            })?;

        unsafe {
            let lib = Library::new(&chosen)
                .map_err(|e| format!("Failed to load {}: {}", chosen.display(), e))?;

            let api = Self {
                fpdf_init_library: load_sym!(lib, b"FPDF_InitLibrary\0"),
                fpdf_load_mem_document: load_sym!(lib, b"FPDF_LoadMemDocument\0"),
                fpdf_create_new_document: load_sym!(lib, b"FPDF_CreateNewDocument\0"),
                fpdf_close_document: load_sym!(lib, b"FPDF_CloseDocument\0"),
                fpdf_get_page_count: load_sym!(lib, b"FPDF_GetPageCount\0"),
                fpdf_load_page: load_sym!(lib, b"FPDF_LoadPage\0"),
                fpdf_close_page: load_sym!(lib, b"FPDF_ClosePage\0"),
                fpdf_get_page_width: load_sym!(lib, b"FPDF_GetPageWidth\0"),
                fpdf_get_page_height: load_sym!(lib, b"FPDF_GetPageHeight\0"),
                fpdf_save_as_copy: load_sym!(lib, b"FPDF_SaveAsCopy\0"),
                fpdf_get_last_error: load_sym!(lib, b"FPDF_GetLastError\0"),

                fpdf_page_new: load_sym!(lib, b"FPDFPage_New\0"),
                fpdf_page_delete: load_sym!(lib, b"FPDFPage_Delete\0"),
                fpdf_page_get_media_box: load_sym!(lib, b"FPDFPage_GetMediaBox\0"),
                fpdf_page_set_media_box: load_sym!(lib, b"FPDFPage_SetMediaBox\0"),
                fpdf_page_get_crop_box: load_sym!(lib, b"FPDFPage_GetCropBox\0"),
                fpdf_page_set_crop_box: load_sym!(lib, b"FPDFPage_SetCropBox\0"),
                fpdf_page_get_rotation: load_sym!(lib, b"FPDFPage_GetRotation\0"),
                fpdf_page_set_rotation: load_sym!(lib, b"FPDFPage_SetRotation\0"),
                fpdf_page_generate_content: load_sym!(lib, b"FPDFPage_GenerateContent\0"),
                fpdf_page_flatten: load_sym!(lib, b"FPDFPage_Flatten\0"),

                fpdf_bitmap_create_ex: load_sym!(lib, b"FPDFBitmap_CreateEx\0"),
                fpdf_bitmap_fill_rect: load_sym!(lib, b"FPDFBitmap_FillRect\0"),
                fpdf_render_page_bitmap: load_sym!(lib, b"FPDF_RenderPageBitmap\0"),
                fpdf_bitmap_destroy: load_sym!(lib, b"FPDFBitmap_Destroy\0"),

                fpdf_page_count_objects: load_sym!(lib, b"FPDFPage_CountObjects\0"),
                fpdf_page_get_object: load_sym!(lib, b"FPDFPage_GetObject\0"),
                fpdf_page_obj_get_type: load_sym!(lib, b"FPDFPageObj_GetType\0"),
                fpdf_page_obj_get_bounds: load_sym!(lib, b"FPDFPageObj_GetBounds\0"),
                fpdf_page_obj_get_matrix: load_sym!(lib, b"FPDFPageObj_GetMatrix\0"),
                fpdf_page_obj_set_matrix: load_sym!(lib, b"FPDFPageObj_SetMatrix\0"),
                fpdf_page_obj_transform: load_sym!(lib, b"FPDFPageObj_Transform\0"),
                fpdf_page_obj_get_fill_color: load_sym!(lib, b"FPDFPageObj_GetFillColor\0"),
                fpdf_page_obj_set_fill_color: load_sym!(lib, b"FPDFPageObj_SetFillColor\0"),
                fpdf_page_obj_get_stroke_color: load_sym!(lib, b"FPDFPageObj_GetStrokeColor\0"),
                fpdf_page_obj_set_stroke_color: load_sym!(lib, b"FPDFPageObj_SetStrokeColor\0"),
                fpdf_page_obj_get_stroke_width: load_sym!(lib, b"FPDFPageObj_GetStrokeWidth\0"),
                fpdf_page_obj_set_stroke_width: load_sym!(lib, b"FPDFPageObj_SetStrokeWidth\0"),
                fpdf_page_remove_object: load_sym!(lib, b"FPDFPage_RemoveObject\0"),
                fpdf_page_insert_object: load_sym!(lib, b"FPDFPage_InsertObject\0"),
                fpdf_page_insert_object_at_index: load_sym!(lib, b"FPDFPage_InsertObjectAtIndex\0"),
                fpdf_page_obj_destroy: load_sym!(lib, b"FPDFPageObj_Destroy\0"),

                fpdf_page_obj_new_image_obj: load_sym!(lib, b"FPDFPageObj_NewImageObj\0"),
                fpdf_image_obj_set_bitmap: load_sym!(lib, b"FPDFImageObj_SetBitmap\0"),
                fpdf_image_obj_set_matrix: load_sym!(lib, b"FPDFImageObj_SetMatrix\0"),

                fpdf_page_obj_create_new_rect: load_sym!(lib, b"FPDFPageObj_CreateNewRect\0"),
                fpdf_page_obj_create_new_path: load_sym!(lib, b"FPDFPageObj_CreateNewPath\0"),
                fpdf_path_move_to: load_sym!(lib, b"FPDFPath_MoveTo\0"),
                fpdf_path_line_to: load_sym!(lib, b"FPDFPath_LineTo\0"),
                fpdf_path_set_draw_mode: load_sym!(lib, b"FPDFPath_SetDrawMode\0"),
                fpdf_path_get_draw_mode: load_sym!(lib, b"FPDFPath_GetDrawMode\0"),
                fpdf_page_obj_set_dash_array: load_sym!(lib, b"FPDFPageObj_SetDashArray\0"),

                fpdf_text_load_page: load_sym!(lib, b"FPDFText_LoadPage\0"),
                fpdf_text_close_page: load_sym!(lib, b"FPDFText_ClosePage\0"),
                fpdf_text_count_chars: load_sym!(lib, b"FPDFText_CountChars\0"),
                fpdf_text_get_unicode: load_sym!(lib, b"FPDFText_GetUnicode\0"),
                fpdf_text_get_char_angle: load_sym!(lib, b"FPDFText_GetCharAngle\0"),
                fpdf_text_find_start: load_sym!(lib, b"FPDFText_FindStart\0"),
                fpdf_text_find_next: load_sym!(lib, b"FPDFText_FindNext\0"),
                fpdf_text_get_sch_result_index: load_sym!(lib, b"FPDFText_GetSchResultIndex\0"),
                fpdf_text_get_sch_count: load_sym!(lib, b"FPDFText_GetSchCount\0"),
                fpdf_text_count_rects: load_sym!(lib, b"FPDFText_CountRects\0"),
                fpdf_text_get_rect: load_sym!(lib, b"FPDFText_GetRect\0"),
                fpdf_text_find_close: load_sym!(lib, b"FPDFText_FindClose\0"),

                fpdf_text_obj_get_text: load_sym!(lib, b"FPDFTextObj_GetText\0"),
                fpdf_text_obj_get_font: load_sym!(lib, b"FPDFTextObj_GetFont\0"),
                fpdf_text_obj_get_font_size: load_sym!(lib, b"FPDFTextObj_GetFontSize\0"),
                fpdf_text_obj_get_text_render_mode: load_sym!(
                    lib,
                    b"FPDFTextObj_GetTextRenderMode\0"
                ),
                fpdf_text_obj_set_text_render_mode: load_sym!(
                    lib,
                    b"FPDFTextObj_SetTextRenderMode\0"
                ),
                fpdf_text_load_font: load_sym!(lib, b"FPDFText_LoadFont\0"),
                fpdf_text_load_cid_type2_font: load_sym!(lib, b"FPDFText_LoadCidType2Font\0"),
                fpdf_text_load_standard_font: load_sym!(lib, b"FPDFText_LoadStandardFont\0"),
                fpdf_font_close: load_sym!(lib, b"FPDFFont_Close\0"),
                fpdf_font_get_base_font_name: load_sym!(lib, b"FPDFFont_GetBaseFontName\0"),
                fpdf_page_obj_create_text_obj: load_sym!(lib, b"FPDFPageObj_CreateTextObj\0"),
                fpdf_text_set_text: load_sym!(lib, b"FPDFText_SetText\0"),
                fpdf_text_set_charcodes: load_sym!(lib, b"FPDFText_SetCharcodes\0"),

                fpdf_bookmark_get_first_child: load_sym!(lib, b"FPDFBookmark_GetFirstChild\0"),
                fpdf_bookmark_get_next_sibling: load_sym!(lib, b"FPDFBookmark_GetNextSibling\0"),
                fpdf_bookmark_get_title: load_sym!(lib, b"FPDFBookmark_GetTitle\0"),
                fpdf_bookmark_get_dest: load_sym!(lib, b"FPDFBookmark_GetDest\0"),
                fpdf_dest_get_dest_page_index: load_sym!(lib, b"FPDFDest_GetDestPageIndex\0"),

                fpdf_import_pages_by_index: load_sym!(lib, b"FPDF_ImportPagesByIndex\0"),
                fpdf_move_pages: load_sym!(lib, b"FPDF_MovePages\0"),
                fpdf_new_xobject_from_page: load_sym!(lib, b"FPDF_NewXObjectFromPage\0"),
                fpdf_new_form_object_from_xobject: load_sym!(
                    lib,
                    b"FPDF_NewFormObjectFromXObject\0"
                ),
                fpdf_close_xobject: load_sym!(lib, b"FPDF_CloseXObject\0"),

                fpdf_render_page: load_sym!(lib, b"FPDF_RenderPage\0"),
                fpdf_get_meta_text: load_sym!(lib, b"FPDF_GetMetaText\0"),
                fpdf_get_file_version: load_sym!(lib, b"FPDF_GetFileVersion\0"),
                fpdf_get_security_handler_revision: lib
                    .get(b"FPDF_GetSecurityHandlerRevision\0")
                    .ok()
                    .map(|s| *s),
                fpdf_get_doc_permissions: lib
                    .get(b"FPDF_GetDocPermissions\0")
                    .ok()
                    .map(|s| *s),
                fpdf_text_get_loose_char_box: load_sym!(lib, b"FPDFText_GetLooseCharBox\0"),

                fpdf_page_create_annot: load_sym!(lib, b"FPDFPage_CreateAnnot\0"),
                fpdf_page_get_annot_count: load_sym!(lib, b"FPDFPage_GetAnnotCount\0"),
                fpdf_page_get_annot: load_sym!(lib, b"FPDFPage_GetAnnot\0"),
                fpdf_page_close_annot: load_sym!(lib, b"FPDFPage_CloseAnnot\0"),
                fpdf_page_remove_annot: load_sym!(lib, b"FPDFPage_RemoveAnnot\0"),
                fpdf_annot_get_subtype: load_sym!(lib, b"FPDFAnnot_GetSubtype\0"),
                fpdf_annot_set_rect: load_sym!(lib, b"FPDFAnnot_SetRect\0"),
                fpdf_annot_get_rect: load_sym!(lib, b"FPDFAnnot_GetRect\0"),
                fpdf_annot_set_color: load_sym!(lib, b"FPDFAnnot_SetColor\0"),
                fpdf_annot_get_color: load_sym!(lib, b"FPDFAnnot_GetColor\0"),
                fpdf_annot_set_border: load_sym!(lib, b"FPDFAnnot_SetBorder\0"),
                fpdf_annot_set_flags: load_sym!(lib, b"FPDFAnnot_SetFlags\0"),
                fpdf_annot_set_string_value: load_sym!(lib, b"FPDFAnnot_SetStringValue\0"),
                fpdf_annot_get_string_value: load_sym!(lib, b"FPDFAnnot_GetStringValue\0"),
                fpdf_annot_append_attachment_points: load_sym!(
                    lib,
                    b"FPDFAnnot_AppendAttachmentPoints\0"
                ),
                fpdf_annot_add_ink_stroke: load_sym!(lib, b"FPDFAnnot_AddInkStroke\0"),
                fpdf_annot_remove_ink_list: lib
                    .get(b"FPDFAnnot_RemoveInkList\0")
                    .ok()
                    .map(|s| *s),
                fpdf_annot_get_ink_list_count: lib
                    .get(b"FPDFAnnot_GetInkListCount\0")
                    .ok()
                    .map(|s| *s),
                fpdf_annot_get_ink_list_path: lib
                    .get(b"FPDFAnnot_GetInkListPath\0")
                    .ok()
                    .map(|s| *s),
                fpdf_annot_get_object_count: load_sym!(lib, b"FPDFAnnot_GetObjectCount\0"),
                fpdf_annot_get_object: load_sym!(lib, b"FPDFAnnot_GetObject\0"),
                fpdf_annot_append_object: load_sym!(lib, b"FPDFAnnot_AppendObject\0"),
                fpdf_path_close: load_sym!(lib, b"FPDFPath_Close\0"),

                fpdf_bitmap_get_format: load_sym!(lib, b"FPDFBitmap_GetFormat\0"),
                fpdf_bitmap_get_buffer: load_sym!(lib, b"FPDFBitmap_GetBuffer\0"),
                fpdf_bitmap_get_width: load_sym!(lib, b"FPDFBitmap_GetWidth\0"),
                fpdf_bitmap_get_height: load_sym!(lib, b"FPDFBitmap_GetHeight\0"),
                fpdf_bitmap_get_stride: load_sym!(lib, b"FPDFBitmap_GetStride\0"),
                fpdf_image_obj_get_bitmap: load_sym!(lib, b"FPDFImageObj_GetBitmap\0"),
                fpdf_image_obj_get_rendered_bitmap: lib
                    .get(b"FPDFImageObj_GetRenderedBitmap\0")
                    .ok()
                    .map(|s| *s),
                fpdf_image_obj_get_image_metadata: lib
                    .get(b"FPDFImageObj_GetImageMetadata\0")
                    .ok()
                    .map(|s| *s),
                fpdf_image_obj_get_image_pixel_size: load_sym!(
                    lib,
                    b"FPDFImageObj_GetImagePixelSize\0"
                ),
                fpdf_image_obj_get_image_data_raw: lib
                    .get(b"FPDFImageObj_GetImageDataRaw\0")
                    .ok()
                    .map(|s| *s),
                fpdf_image_obj_load_jpeg_file_inline: load_sym!(
                    lib,
                    b"FPDFImageObj_LoadJpegFileInline\0"
                ),
                fpdf_page_obj_add_mark: load_sym!(lib, b"FPDFPageObj_AddMark\0"),
                fpdf_page_obj_count_marks: load_sym!(lib, b"FPDFPageObj_CountMarks\0"),
                fpdf_page_obj_get_mark: load_sym!(lib, b"FPDFPageObj_GetMark\0"),
                fpdf_page_obj_remove_mark: load_sym!(lib, b"FPDFPageObj_RemoveMark\0"),
                fpdf_page_obj_mark_get_name: load_sym!(lib, b"FPDFPageObjMark_GetName\0"),
                fpdf_page_obj_mark_set_string_param: load_sym!(
                    lib,
                    b"FPDFPageObjMark_SetStringParam\0"
                ),
                fpdf_page_obj_mark_get_param_string_value: load_sym!(
                    lib,
                    b"FPDFPageObjMark_GetParamStringValue\0"
                ),
                fpdf_page_obj_mark_get_param_int_value: lib
                    .get(b"FPDFPageObjMark_GetParamIntValue\0")
                    .ok()
                    .map(|s| *s),
                fpdf_page_obj_mark_remove_param: lib
                    .get(b"FPDFPageObjMark_RemoveParam\0")
                    .ok()
                    .map(|s| *s),
                fpdf_doc_init_form_fill_environment: load_sym!(
                    lib,
                    b"FPDFDOC_InitFormFillEnvironment\0"
                ),
                fpdf_doc_exit_form_fill_environment: load_sym!(
                    lib,
                    b"FPDFDOC_ExitFormFillEnvironment\0"
                ),
                form_on_after_load_page: load_sym!(lib, b"FORM_OnAfterLoadPage\0"),
                form_on_before_close_page: load_sym!(lib, b"FORM_OnBeforeClosePage\0"),
                fpdf_ffl_draw: load_sym!(lib, b"FPDF_FFLDraw\0"),
                fpdf_set_form_field_highlight_alpha: lib
                    .get(b"FPDF_SetFormFieldHighlightAlpha\0")
                    .ok()
                    .map(|s| *s),
                fpdf_annot_get_form_field_type: lib
                    .get(b"FPDFAnnot_GetFormFieldType\0")
                    .ok()
                    .map(|s| *s),
                fpdf_annot_get_form_field_name: lib
                    .get(b"FPDFAnnot_GetFormFieldName\0")
                    .ok()
                    .map(|s| *s),
                fpdf_get_signature_count: lib.get(b"FPDF_GetSignatureCount\0").ok().map(|s| *s),
                fpdf_get_signature_object: lib.get(b"FPDF_GetSignatureObject\0").ok().map(|s| *s),
                fpdf_signature_obj_get_contents: lib
                    .get(b"FPDFSignatureObj_GetContents\0")
                    .ok()
                    .map(|s| *s),
                fpdf_signature_obj_get_byte_range: lib
                    .get(b"FPDFSignatureObj_GetByteRange\0")
                    .ok()
                    .map(|s| *s),
                fpdf_signature_obj_get_sub_filter: lib
                    .get(b"FPDFSignatureObj_GetSubFilter\0")
                    .ok()
                    .map(|s| *s),
                fpdf_signature_obj_get_reason: lib
                    .get(b"FPDFSignatureObj_GetReason\0")
                    .ok()
                    .map(|s| *s),
                fpdf_signature_obj_get_time: lib
                    .get(b"FPDFSignatureObj_GetTime\0")
                    .ok()
                    .map(|s| *s),
                fpdf_signature_obj_get_doc_mdp_permission: lib
                    .get(b"FPDFSignatureObj_GetDocMDPPermission\0")
                    .ok()
                    .map(|s| *s),
                fpdf_page_obj_get_rotated_bounds: lib
                    .get(b"FPDFPageObj_GetRotatedBounds\0")
                    .ok()
                    .map(|s| *s),
                fpdf_page_obj_transform_clip_path: lib
                    .get(b"FPDFPageObj_TransformClipPath\0")
                    .ok()
                    .map(|s| *s),
                fpdf_page_obj_set_is_active: lib
                    .get(b"FPDFPageObj_SetIsActive\0")
                    .ok()
                    .map(|s| *s),
                fpdf_page_obj_get_dash_count: lib
                    .get(b"FPDFPageObj_GetDashCount\0")
                    .ok()
                    .map(|s| *s),
                fpdf_page_obj_get_dash_array: lib
                    .get(b"FPDFPageObj_GetDashArray\0")
                    .ok()
                    .map(|s| *s),
                fpdf_page_obj_get_line_cap: lib
                    .get(b"FPDFPageObj_GetLineCap\0")
                    .ok()
                    .map(|s| *s),
                fpdf_page_obj_set_line_cap: lib
                    .get(b"FPDFPageObj_SetLineCap\0")
                    .ok()
                    .map(|s| *s),
                fpdf_page_obj_get_line_join: lib
                    .get(b"FPDFPageObj_GetLineJoin\0")
                    .ok()
                    .map(|s| *s),
                fpdf_page_obj_set_line_join: lib
                    .get(b"FPDFPageObj_SetLineJoin\0")
                    .ok()
                    .map(|s| *s),
                fpdf_page_obj_set_blend_mode: lib
                    .get(b"FPDFPageObj_SetBlendMode\0")
                    .ok()
                    .map(|s| *s),
                fpdf_page_obj_get_clip_path: lib
                    .get(b"FPDFPageObj_GetClipPath\0")
                    .ok()
                    .map(|s| *s),
                fpdf_clip_path_count_paths: lib
                    .get(b"FPDFClipPath_CountPaths\0")
                    .ok()
                    .map(|s| *s),
                fpdf_clip_path_count_path_segments: lib
                    .get(b"FPDFClipPath_CountPathSegments\0")
                    .ok()
                    .map(|s| *s),
                fpdf_clip_path_get_path_segment: lib
                    .get(b"FPDFClipPath_GetPathSegment\0")
                    .ok()
                    .map(|s| *s),
                fpdf_page_obj_has_transparency: lib
                    .get(b"FPDFPageObj_HasTransparency\0")
                    .ok()
                    .map(|s| *s),
                fpdf_font_get_family_name: lib
                    .get(b"FPDFFont_GetFamilyName\0")
                    .ok()
                    .map(|s| *s),
                fpdf_font_get_weight: lib.get(b"FPDFFont_GetWeight\0").ok().map(|s| *s),
                fpdf_font_get_italic_angle: lib
                    .get(b"FPDFFont_GetItalicAngle\0")
                    .ok()
                    .map(|s| *s),
                fpdf_font_get_flags: lib.get(b"FPDFFont_GetFlags\0").ok().map(|s| *s),
                fpdf_font_get_ascent: lib.get(b"FPDFFont_GetAscent\0").ok().map(|s| *s),
                fpdf_font_get_descent: lib.get(b"FPDFFont_GetDescent\0").ok().map(|s| *s),
                fpdf_font_get_is_embedded: lib
                    .get(b"FPDFFont_GetIsEmbedded\0")
                    .ok()
                    .map(|s| *s),
                fpdf_path_count_segments: lib
                    .get(b"FPDFPath_CountSegments\0")
                    .ok()
                    .map(|s| *s),
                fpdf_path_get_path_segment: lib
                    .get(b"FPDFPath_GetPathSegment\0")
                    .ok()
                    .map(|s| *s),
                fpdf_path_segment_get_point: lib
                    .get(b"FPDFPathSegment_GetPoint\0")
                    .ok()
                    .map(|s| *s),
                fpdf_path_segment_get_type: lib
                    .get(b"FPDFPathSegment_GetType\0")
                    .ok()
                    .map(|s| *s),
                fpdf_path_segment_get_close: lib
                    .get(b"FPDFPathSegment_GetClose\0")
                    .ok()
                    .map(|s| *s),
                fpdf_path_bezier_to: lib.get(b"FPDFPath_BezierTo\0").ok().map(|s| *s),
                fpdf_form_obj_count_objects: lib
                    .get(b"FPDFFormObj_CountObjects\0")
                    .ok()
                    .map(|s| *s),
                fpdf_form_obj_get_object: lib
                    .get(b"FPDFFormObj_GetObject\0")
                    .ok()
                    .map(|s| *s),
                fpdf_text_get_char_origin: lib
                    .get(b"FPDFText_GetCharOrigin\0")
                    .ok()
                    .map(|s| *s),
                fpdf_text_get_char_box: lib
                    .get(b"FPDFText_GetCharBox\0")
                    .ok()
                    .map(|s| *s),
                fpdf_text_get_text_object: lib
                    .get(b"FPDFText_GetTextObject\0")
                    .ok()
                    .map(|s| *s),
                _lib: lib,
            };

            (api.fpdf_init_library)();
            Ok(api)
        }
    }
}

pub fn with_pdfium<F, R>(f: F) -> PdfResult<R>
where
    F: FnOnce(&PdfiumApi) -> PdfResult<R>,
{
    let _guard = PDFIUM_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let res = PDFIUM_INSTANCE.get_or_init(PdfiumApi::load);
    match res {
        Ok(api) => f(api),
        Err(e) => Err(PdfError::PdfiumLoad(e.clone())),
    }
}

pub fn with_cached_doc<L, F, R>(
    doc_id: &str,
    revision: u64,
    load_snapshot: L,
    f: F,
) -> PdfResult<R>
where
    L: FnOnce() -> PdfResult<(Arc<Vec<u8>>, Option<String>)>,
    F: FnOnce(&PdfiumApi, &OwnedDoc<'static>) -> PdfResult<R>,
{
    // Taken before PDFIUM_LOCK: the snapshot waits for the session lock, and undo/redo hold that
    // one while waiting for PDFium. It only clones an `Arc`, so a cache hit loses nothing.
    let snapshot = load_snapshot();
    let mut state = PDFIUM_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let api = match PDFIUM_INSTANCE.get_or_init(PdfiumApi::load) {
        Ok(a) => a,
        Err(e) => return Err(PdfError::PdfiumLoad(e.clone())),
    };

    // Never re-insert a closed document back into the global read cache if `close_doc` raced
    // between `load_snapshot()` and acquiring `PDFIUM_LOCK`.
    if state.closed_ids.iter().any(|id| id == doc_id) {
        let (bytes, pw) = snapshot?;
        let doc = OwnedDoc::from_arc_bytes(api, bytes, pw.as_deref())?;
        return f(api, &doc);
    }

    if let Some(pos) = state
        .entries
        .iter()
        .position(|c| c.doc_id == doc_id && c.revision == revision)
    {
        let last = state.entries.len() - 1;
        if pos != last {
            let item = state.entries.remove(pos);
            state.entries.push(item);
        }
        let entry = state.entries.last().unwrap();
        return f(api, &entry.doc);
    }

    state.entries.retain(|c| c.doc_id != doc_id);
    let (bytes, pw) = snapshot?;
    let doc = OwnedDoc::from_arc_bytes(api, bytes, pw.as_deref())?;
    while state.entries.len() >= MAX_READ_CACHE {
        state.entries.remove(0);
    }
    state.entries.push(CachedReadDoc {
        doc_id: doc_id.to_string(),
        revision,
        doc,
    });
    let entry = state.entries.last().unwrap();
    f(api, &entry.doc)
}

pub fn evict_cached_doc(doc_id: &str) {
    let mut state = PDFIUM_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    state.entries.retain(|c| c.doc_id != doc_id);
}

/// Evicts `doc_id` from the read cache and marks it permanently closed so an in-flight
/// `with_cached_doc` that snapshotted before `close_doc` cannot re-insert it.
pub fn close_cached_doc(doc_id: &str) {
    let mut state = PDFIUM_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    state.entries.retain(|c| c.doc_id != doc_id);
    if !state.closed_ids.iter().any(|id| id == doc_id) {
        while state.closed_ids.len() >= MAX_CLOSED_IDS {
            state.closed_ids.pop_front();
        }
        state.closed_ids.push_back(doc_id.to_string());
    }
}

#[cfg(test)]
pub(crate) fn is_doc_in_read_cache(doc_id: &str) -> bool {
    let state = PDFIUM_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    state.entries.iter().any(|c| c.doc_id == doc_id)
}

/// Owned PDFium document paired with the pinned backing byte buffer and FormFillEnvironment
/// so `FPDFDOC_ExitFormFillEnvironment` and `FPDF_CloseDocument` always run BEFORE buffers drop.
pub struct OwnedDoc<'a> {
    api: &'a PdfiumApi,
    pub doc: FpdfDocument,
    pub form_handle: FpdfFormHandle,
    _form_info: Option<Box<FpdfFormFillInfo>>,
    _backing: Arc<Vec<u8>>,
}

// SAFETY: All access to cached `OwnedDoc<'static>` instances is serialized by `PDFIUM_LOCK`.
unsafe impl Send for OwnedDoc<'static> {}

impl<'a> OwnedDoc<'a> {
    pub fn from_arc_bytes(
        api: &'a PdfiumApi,
        bytes: Arc<Vec<u8>>,
        password: Option<&str>,
    ) -> PdfResult<Self> {
        let c_pw = match password {
            Some(s) => match std::ffi::CString::new(s) {
                Ok(c) => Some(c),
                // NUL bytes cannot be represented in PDFium C-string passwords; reject as invalid
                // password instead of truncating to empty string `""` (which opens owner-only PDFs).
                Err(_) => return Err(PdfError::LoadFailed(4)),
            },
            None => None,
        };
        let pw_ptr = c_pw.as_ref().map_or(std::ptr::null(), |c| c.as_ptr());
        let doc = unsafe {
            (api.fpdf_load_mem_document)(
                bytes.as_ptr() as *const c_void,
                bytes.len() as c_int,
                pw_ptr,
            )
        };
        if doc.is_null() {
            let err = unsafe { (api.fpdf_get_last_error)() } as u32;
            return Err(PdfError::LoadFailed(err));
        }
        let mut form_info = Box::new(FpdfFormFillInfo::new());
        let form_handle = unsafe {
            let fh = (api.fpdf_doc_init_form_fill_environment)(
                doc,
                &mut *form_info as *mut FpdfFormFillInfo,
            );
            if !fh.is_null() {
                if let Some(set_alpha) = api.fpdf_set_form_field_highlight_alpha {
                    set_alpha(fh, 0);
                }
            }
            fh
        };
        Ok(Self {
            api,
            doc,
            form_handle,
            _form_info: Some(form_info),
            _backing: bytes,
        })
    }

    pub fn from_bytes(api: &'a PdfiumApi, bytes: Vec<u8>, password: Option<&str>) -> PdfResult<Self> {
        Self::from_arc_bytes(api, Arc::new(bytes), password)
    }

    pub fn new_empty(api: &'a PdfiumApi) -> PdfResult<Self> {
        let doc = unsafe { (api.fpdf_create_new_document)() };
        if doc.is_null() {
            return Err(PdfError::Other("FPDF_CreateNewDocument failed".into()));
        }
        Ok(Self {
            api,
            doc,
            form_handle: std::ptr::null_mut(),
            _form_info: None,
            _backing: Arc::new(Vec::new()),
        })
    }

    pub fn page_count(&self) -> usize {
        let n = unsafe { (self.api.fpdf_get_page_count)(self.doc) };
        n.max(0) as usize
    }

    pub fn has_signatures(&self) -> bool {
        self.api
            .fpdf_get_signature_count
            .map(|f| unsafe { f(self.doc) > 0 })
            .unwrap_or(false)
    }

    /// Returns the PDF security handler revision (>= 0 if encrypted, -1 if unencrypted).
    pub fn security_handler_revision(&self) -> i32 {
        self.api
            .fpdf_get_security_handler_revision
            .map(|f| unsafe { f(self.doc) })
            .unwrap_or(-1)
    }

    pub fn is_encrypted(&self) -> bool {
        self.security_handler_revision() >= 0
    }

    pub fn doc_permissions(&self) -> u32 {
        self.api
            .fpdf_get_doc_permissions
            .map(|f| unsafe { f(self.doc) as u32 })
            .unwrap_or(0xFFFF_FFFF)
    }

    pub fn save_to_bytes_with_flags(&self, flags: c_ulong) -> PdfResult<Vec<u8>> {
        let mut writer = VecFileWriter::new();
        // About the size of the source; growing step by step would briefly need three times as much
        writer.buffer.reserve(self._backing.len() + self._backing.len() / 16);
        let ok = unsafe {
            (self.api.fpdf_save_as_copy)(
                self.doc,
                &mut writer.header as *mut FpdfFileWrite,
                flags,
            )
        };
        if ok == 0 {
            return Err(PdfError::Other("FPDF_SaveAsCopy failed".into()));
        }
        Ok(writer.buffer)
    }

    pub fn save_to_bytes_full(&self) -> PdfResult<Vec<u8>> {
        self.save_to_bytes_with_flags(FPDF_NO_INCREMENTAL)
    }

    pub fn save_to_bytes_incremental(&self) -> PdfResult<Vec<u8>> {
        self.save_to_bytes_with_flags(FPDF_INCREMENTAL)
    }

    /// Saves a fully decrypted copy via `FPDF_REMOVE_SECURITY` (flag 3).
    pub fn save_to_bytes_decrypted(&self) -> PdfResult<Vec<u8>> {
        self.save_to_bytes_with_flags(FPDF_REMOVE_SECURITY)
    }

    /// Saves the document; uses `FPDF_INCREMENTAL` automatically when digital signatures are
    /// present so the original signed revision bytes remain intact and recoverable.
    pub fn save_to_bytes(&self) -> PdfResult<Vec<u8>> {
        let flags = if self.has_signatures() {
            FPDF_INCREMENTAL
        } else {
            FPDF_NO_INCREMENTAL
        };
        self.save_to_bytes_with_flags(flags)
    }
}

impl<'a> Drop for OwnedDoc<'a> {
    fn drop(&mut self) {
        if !self.form_handle.is_null() {
            unsafe { (self.api.fpdf_doc_exit_form_fill_environment)(self.form_handle) };
            self.form_handle = std::ptr::null_mut();
        }
        if !self.doc.is_null() {
            unsafe { (self.api.fpdf_close_document)(self.doc) };
            self.doc = std::ptr::null_mut();
        }
    }
}

pub struct OwnedPage<'a> {
    api: &'a PdfiumApi,
    pub page: FpdfPage,
    form_handle: FpdfFormHandle,
}

impl<'a> OwnedPage<'a> {
    #[allow(clippy::not_unsafe_ptr_arg_deref)]
    pub fn load(api: &'a PdfiumApi, doc: FpdfDocument, page_index: usize) -> PdfResult<Self> {
        let count = unsafe { (api.fpdf_get_page_count)(doc) }.max(0) as usize;
        if page_index >= count {
            return Err(PdfError::PageOutOfRange(page_index, count));
        }
        let page = unsafe { (api.fpdf_load_page)(doc, page_index as c_int) };
        if page.is_null() {
            return Err(PdfError::Other(format!(
                "FPDF_LoadPage({}) returned null",
                page_index
            )));
        }
        Ok(Self {
            api,
            page,
            form_handle: std::ptr::null_mut(),
        })
    }

    pub fn load_with_form(
        api: &'a PdfiumApi,
        doc: &'a OwnedDoc<'_>,
        page_index: usize,
    ) -> PdfResult<Self> {
        let mut owned = Self::load(api, doc.doc, page_index)?;
        if !doc.form_handle.is_null() {
            unsafe { (api.form_on_after_load_page)(owned.page, doc.form_handle) };
            owned.form_handle = doc.form_handle;
        }
        Ok(owned)
    }

    pub fn geometry(&self) -> crate::coords::PageGeometry {
        let w = unsafe { (self.api.fpdf_get_page_width)(self.page) } as f32;
        let h = unsafe { (self.api.fpdf_get_page_height)(self.page) } as f32;
        let mut ml = 0.0f32;
        let mut mb = 0.0f32;
        let mut mr = w;
        let mut mt = h;
        unsafe {
            (self.api.fpdf_page_get_media_box)(self.page, &mut ml, &mut mb, &mut mr, &mut mt);
        }
        let mut cl = ml;
        let mut cb = mb;
        let mut cr = mr;
        let mut ct = mt;
        let has_crop = unsafe {
            (self.api.fpdf_page_get_crop_box)(self.page, &mut cl, &mut cb, &mut cr, &mut ct)
        };
        if has_crop == 0 || (cr - cl).abs() < 0.5 || (ct - cb).abs() < 0.5 {
            cl = ml;
            cb = mb;
            cr = mr;
            ct = mt;
        }
        let rot = unsafe { (self.api.fpdf_page_get_rotation)(self.page) };
        crate::coords::PageGeometry {
            media_box: [ml, mb, mr, mt],
            crop_box: [cl, cb, cr, ct],
            rotation: rot,
        }
    }
}

impl<'a> Drop for OwnedPage<'a> {
    fn drop(&mut self) {
        if !self.page.is_null() {
            if !self.form_handle.is_null() {
                unsafe { (self.api.form_on_before_close_page)(self.page, self.form_handle) };
                self.form_handle = std::ptr::null_mut();
            }
            unsafe { (self.api.fpdf_close_page)(self.page) };
            self.page = std::ptr::null_mut();
        }
    }
}

pub fn to_utf16_null(s: &str) -> Vec<u16> {
    let mut v: Vec<u16> = s.encode_utf16().collect();
    v.push(0);
    v
}

#[allow(dead_code)]
pub fn _suppress_unused() -> c_long {
    let _ = FPDF_PRINTING;
    let _ = FPDF_INCREMENTAL;
    let _ = std::mem::size_of::<c_uchar>();
    0
}
