//! Raw bindings matching `libvscode-diff/include/types.h`.

#![allow(non_camel_case_types)]

use std::ffi::c_char;
use std::os::raw::c_int;

/// A 1-based, end-exclusive line range.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineRange {
    pub start_line: c_int,
    pub end_line: c_int,
}

/// A 1-based, end-exclusive range with UTF-16 columns.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CharRange {
    pub start_line: c_int,
    pub start_col: c_int,
    pub end_line: c_int,
    pub end_col: c_int,
}

/// Corresponding character ranges on both sides.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RangeMapping {
    pub original: CharRange,
    pub modified: CharRange,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct RangeMappingArray {
    pub mappings: *mut RangeMapping,
    pub count: c_int,
    pub capacity: c_int,
}

/// A line change with optional character ranges.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct DetailedLineRangeMapping {
    pub original: LineRange,
    pub modified: LineRange,
    pub inner_changes: *mut RangeMapping,
    pub inner_change_count: c_int,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct DetailedLineRangeMappingArray {
    pub mappings: *mut DetailedLineRangeMapping,
    pub count: c_int,
    pub capacity: c_int,
}

/// Corresponding line ranges detected as moved.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MovedText {
    pub original: LineRange,
    pub modified: LineRange,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct MovedTextArray {
    pub moves: *mut MovedText,
    pub count: c_int,
    pub capacity: c_int,
}

/// Options for one diff computation.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiffOptions {
    pub ignore_trim_whitespace: bool,
    pub max_computation_time_ms: c_int,
    pub compute_moves: bool,
    pub extend_to_subwords: bool,
}

/// The result of a diff. Heap-allocated by the C; free with [`free_lines_diff`].
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct LinesDiff {
    pub changes: DetailedLineRangeMappingArray,
    pub moves: MovedTextArray,
    pub hit_timeout: bool,
}

unsafe extern "C" {
    /// Computes a diff and returns an allocation owned by the caller.
    ///
    /// Empty inputs use `[""]`.
    ///
    /// # Safety
    ///
    /// Each array contains `count` valid NUL-terminated pointers, and `options`
    /// is valid.
    pub fn compute_diff(
        original_lines: *const *const c_char,
        original_count: c_int,
        modified_lines: *const *const c_char,
        modified_count: c_int,
        options: *const DiffOptions,
    ) -> *mut LinesDiff;

    /// Releases a result from [`compute_diff`].
    ///
    /// # Safety
    ///
    /// `diff` must be null or a live result from [`compute_diff`].
    pub fn free_lines_diff(diff: *mut LinesDiff);

    /// The engine's version string, statically allocated. Never null.
    pub fn get_version() -> *const c_char;
}
