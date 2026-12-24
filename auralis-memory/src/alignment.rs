//! Alignment and page-count arithmetic with checked overflow paths.

use crate::address::PAGE_SIZE;

/// Align `value` up to a power-of-two alignment, returning `None` on overflow.
pub const fn checked_align_up(value: usize, align: usize) -> Option<usize> {
    if align == 0 || !align.is_power_of_two() {
        return None;
    }
    let mask = align - 1;
    let Some(added) = value.checked_add(mask) else {
        return None;
    };
    Some(added & !mask)
}

/// Align `value` down to a power-of-two alignment, returning `None` for an invalid alignment.
pub const fn checked_align_down(value: usize, align: usize) -> Option<usize> {
    if align == 0 || !align.is_power_of_two() {
        return None;
    }
    Some(value & !(align - 1))
}

/// Align a value up to a page boundary (legacy convenience helper).
pub const fn align_up(addr: usize, page_size: usize) -> usize {
    match checked_align_up(addr, page_size) {
        Some(value) => value,
        None => usize::MAX,
    }
}

/// Align a value down to a page boundary (legacy convenience helper).
pub const fn align_down(addr: usize, page_size: usize) -> usize {
    match checked_align_down(addr, page_size) {
        Some(value) => value,
        None => addr,
    }
}

/// Align a physical address up to a 4 KiB boundary.
pub const fn align_phys_up(addr: usize) -> usize {
    align_up(addr, PAGE_SIZE)
}

/// Align a physical address down to a 4 KiB boundary.
pub const fn align_phys_down(addr: usize) -> usize {
    align_down(addr, PAGE_SIZE)
}

/// Calculate the number of 4 KiB frames needed for `length` bytes, rounded up.
pub const fn len_to_frames(length: usize) -> usize {
    if length == 0 {
        0
    } else {
        (length - 1) / PAGE_SIZE + 1
    }
}

/// Checked page-count calculation for `length` bytes.
pub const fn checked_len_to_frames(length: usize) -> Option<usize> {
    let frames = len_to_frames(length);
    if frames == 0 && length != 0 {
        None
    } else {
        Some(frames)
    }
}

/// Calculate the byte length covered by `frames` 4 KiB frames.
pub const fn frames_to_len(frames: usize) -> usize {
    frames.saturating_mul(PAGE_SIZE)
}

/// Checked byte-length calculation for a frame count.
pub const fn checked_frames_to_len(frames: usize) -> Option<usize> {
    frames.checked_mul(PAGE_SIZE)
}
