//! Bitmap-based physical frame allocator.
//!
//! The allocator is `no_std`, contains no heap-allocated state, and uses a
//! fixed-capacity inline bitmap chosen at compile time through a const generic.
//! Each bit represents one 4 KiB physical frame:
//!
//! * `allocated[bit] == 1` means the frame is unavailable (reserved or in use).
//! * `reserved[bit] == 1` means the frame is permanently reserved and must
//!   never be returned to the free pool through [`FrameAllocator::free_frame`].
//!
//! Two bitmaps (rather than a `Vec` of reserved ranges) mean memory-map
//! initialization has no hidden heap allocation and no fixed limit on the
//! number of discontiguous reserved regions.

use crate::address::{
    checked_frame_to_phys, is_phys_aligned, phys_to_frame, PhysAddr, MAX_PHYS_ADDR, PAGE_SIZE,
};
use crate::memory_map::MemoryRegion;
use crate::types::AllocError;

/// Default bitmap capacity: 4096 words * 64 frames = 262,144 frames (1 GiB).
pub const DEFAULT_BITMAP_WORDS: usize = 4096;

/// A source of physical frames for page-table allocation.
///
/// Page-table algorithms depend on this trait rather than on a concrete
/// allocator so that the same production code works with the kernel allocator
/// and with host-test allocators.
pub trait FrameSource {
    /// Allocate one 4 KiB physical frame, returning its base address.
    fn allocate_phys_frame(&mut self) -> Option<PhysAddr>;

    /// Return one previously allocated 4 KiB physical frame.
    fn free_phys_frame(&mut self, frame: PhysAddr) -> Result<(), AllocError>;
}

/// Bitmap-based physical frame allocator.
#[derive(Debug)]
pub struct FrameAllocator<const BITMAP_WORDS: usize = DEFAULT_BITMAP_WORDS> {
    allocated: [u64; BITMAP_WORDS],
    reserved: [u64; BITMAP_WORDS],
    total_frames: usize,
    free_frames: usize,
}

impl<const BITMAP_WORDS: usize> FrameAllocator<BITMAP_WORDS> {
    /// Maximum number of frames this allocator specialization can track.
    pub const fn capacity_frames() -> usize {
        BITMAP_WORDS * 64
    }

    /// Create an allocator that initially manages `total_frames` free frames.
    ///
    /// `total_frames` must not exceed [`Self::capacity_frames`].
    pub const fn new(total_frames: usize) -> Result<Self, AllocError> {
        if total_frames > Self::capacity_frames() {
            return Err(AllocError::InvalidCapacity);
        }
        Ok(Self {
            allocated: [0u64; BITMAP_WORDS],
            reserved: [0u64; BITMAP_WORDS],
            total_frames,
            free_frames: total_frames,
        })
    }

    /// Create an allocator initialized directly from a physical memory map.
    pub fn from_memory_map(
        regions: &[MemoryRegion],
        kernel_start: PhysAddr,
        kernel_end: PhysAddr,
    ) -> Result<Self, AllocError> {
        let mut allocator = Self::new(0)?;
        allocator.init_from_map(regions, kernel_start, kernel_end)?;
        Ok(allocator)
    }

    /// Initialize tracking state from a Limine-style physical memory map.
    ///
    /// All frames in the map's tracked span start unavailable. Only frames in
    /// [`crate::types::MemoryType::Available`] regions that do not overlap a
    /// reserved region or the kernel image become allocatable. The tracked
    /// frame count is derived from the highest frame referenced by the map and
    /// the kernel image range.
    ///
    /// The kernel image range `[kernel_start, kernel_end)` is rounded outward
    /// to whole 4 KiB frames and permanently reserved. Reserved regions above
    /// the allocator's capacity are ignored (they cannot be allocated anyway);
    /// an available region or kernel image that exceeds capacity returns
    /// [`AllocError::CapacityExceeded`].
    pub fn init_from_map(
        &mut self,
        regions: &[MemoryRegion],
        kernel_start: PhysAddr,
        kernel_end: PhysAddr,
    ) -> Result<(), AllocError> {
        let capacity = Self::capacity_frames();
        let mut required_frames = 0usize;

        // Pass 1: validate entries and determine the required tracked span.
        for region in regions {
            let (start, end) = region.frame_range()?;
            if end == start {
                continue;
            }
            if region.memory_type.is_available() {
                if end > capacity {
                    return Err(AllocError::CapacityExceeded);
                }
                required_frames = required_frames.max(end);
            } else if start < capacity {
                required_frames = required_frames.max(end.min(capacity));
            }
        }

        let kernel_range = kernel_frame_range(kernel_start, kernel_end)?;
        let (kernel_start_frame, kernel_end_frame) = match kernel_range {
            Some((start, end)) => {
                if end > capacity {
                    return Err(AllocError::CapacityExceeded);
                }
                required_frames = required_frames.max(end);
                (Some(start), Some(end))
            }
            None => (None, None),
        };

        if required_frames > capacity {
            return Err(AllocError::CapacityExceeded);
        }

        // Start with every tracked frame unavailable; available regions will
        // clear bits that are not reserved.
        self.allocated = [u64::MAX; BITMAP_WORDS];
        self.reserved = [0u64; BITMAP_WORDS];
        self.total_frames = required_frames;
        self.free_frames = 0;

        // Pass 2: record permanently reserved regions (clipped to tracked span).
        for region in regions {
            if region.memory_type.is_available() {
                continue;
            }
            let (start, end) = region.frame_range()?;
            let start = start.min(required_frames);
            let end = end.min(required_frames);
            if start < end {
                set_bit_range(&mut self.reserved, start, end);
                set_bit_range(&mut self.allocated, start, end);
            }
        }
        if let (Some(start), Some(end)) = (kernel_start_frame, kernel_end_frame) {
            set_bit_range(&mut self.reserved, start, end);
            set_bit_range(&mut self.allocated, start, end);
        }

        // Pass 3: free available frames that are not permanently reserved.
        for region in regions {
            if !region.memory_type.is_available() {
                continue;
            }
            let (start, end) = region.frame_range()?;
            let start = start.min(required_frames);
            let end = end.min(required_frames);
            for frame in start..end {
                if !test_bit(&self.reserved, frame) && test_bit(&self.allocated, frame) {
                    clear_bit(&mut self.allocated, frame);
                    self.free_frames += 1;
                }
            }
        }

        // Hole protection: any tracked frame still marked allocated but not
        // explicitly made available by the map is permanently reserved.
        // This prevents free_frame() from making untracked/unavailable holes
        // allocatable, which would violate the allocator's invariants.
        for frame in 0..self.total_frames {
            if test_bit(&self.allocated, frame) && !test_bit(&self.reserved, frame) {
                set_bit(&mut self.reserved, frame);
            }
        }

        Ok(())
    }

    /// Allocate a free physical frame, returning its frame index.
    pub fn allocate_frame(&mut self) -> Option<usize> {
        if self.free_frames == 0 || self.total_frames == 0 {
            return None;
        }
        let words = (self.total_frames + 63) / 64;
        for word_index in 0..words {
            let mut free_bits = !self.allocated[word_index];
            if word_index + 1 == words {
                let valid = self.total_frames % 64;
                if valid != 0 {
                    free_bits &= (1u64 << valid) - 1;
                }
            }
            if free_bits != 0 {
                let offset = free_bits.trailing_zeros() as usize;
                let frame = word_index * 64 + offset;
                if frame >= self.total_frames {
                    continue;
                }
                self.allocated[word_index] |= 1u64 << offset;
                self.free_frames -= 1;
                return Some(frame);
            }
        }
        None
    }

    /// Allocate a contiguous run of `count` free frames, returning the first frame index.
    pub fn allocate_contiguous(&mut self, count: usize) -> Option<usize> {
        if count == 0 {
            return Some(0);
        }
        if count > self.free_frames || count > self.total_frames {
            return None;
        }
        let mut run_start = 0usize;
        let mut run_len = 0usize;
        for frame in 0..self.total_frames {
            if !test_bit(&self.allocated, frame) {
                if run_len == 0 {
                    run_start = frame;
                }
                run_len += 1;
                if run_len == count {
                    set_bit_range(&mut self.allocated, run_start, run_start + count);
                    self.free_frames -= count;
                    return Some(run_start);
                }
            } else {
                run_len = 0;
            }
        }
        None
    }

    /// Mark a frame index as allocated without making it permanently reserved.
    pub fn mark_range_allocated(
        &mut self,
        start_frame: usize,
        end_frame: usize,
    ) -> Result<(), AllocError> {
        if start_frame > end_frame || end_frame > self.total_frames {
            return Err(AllocError::OutOfBounds);
        }
        for frame in start_frame..end_frame {
            if !test_bit(&self.allocated, frame) {
                set_bit(&mut self.allocated, frame);
                self.free_frames = self.free_frames.saturating_sub(1);
            }
        }
        Ok(())
    }

    /// Mark a frame index range as permanently reserved and allocated.
    pub fn mark_range_reserved(
        &mut self,
        start_frame: usize,
        end_frame: usize,
    ) -> Result<(), AllocError> {
        if start_frame > end_frame || end_frame > self.total_frames {
            return Err(AllocError::OutOfBounds);
        }
        for frame in start_frame..end_frame {
            if !test_bit(&self.allocated, frame) {
                self.free_frames = self.free_frames.saturating_sub(1);
            }
            set_bit(&mut self.reserved, frame);
            set_bit(&mut self.allocated, frame);
        }
        Ok(())
    }

    /// Free a previously allocated frame.
    ///
    /// Returns [`AllocError::DoubleFree`] when the frame is already free and
    /// [`AllocError::ReservedFrame`] for permanently reserved memory.
    pub fn free_frame(&mut self, frame: usize) -> Result<(), AllocError> {
        if frame >= self.total_frames {
            return Err(AllocError::OutOfBounds);
        }
        if test_bit(&self.reserved, frame) {
            return Err(AllocError::ReservedFrame);
        }
        if !test_bit(&self.allocated, frame) {
            return Err(AllocError::DoubleFree);
        }
        clear_bit(&mut self.allocated, frame);
        self.free_frames += 1;
        Ok(())
    }

    /// Return true when `frame` is allocated or outside the tracked range.
    pub fn is_frame_allocated(&self, frame: usize) -> bool {
        if frame >= self.total_frames {
            return true;
        }
        test_bit(&self.allocated, frame)
    }

    /// Return true when `frame` is permanently reserved.
    pub fn is_frame_reserved(&self, frame: usize) -> bool {
        if frame >= self.total_frames {
            return false;
        }
        test_bit(&self.reserved, frame)
    }

    /// Return true when `frame` is currently free and inside the tracked range.
    pub fn is_frame_free(&self, frame: usize) -> bool {
        frame < self.total_frames && !test_bit(&self.allocated, frame)
    }

    /// Number of currently free frames.
    pub fn free_frame_count(&self) -> usize {
        self.free_frames
    }

    /// Number of frames tracked by the allocator.
    pub fn total_frame_count(&self) -> usize {
        self.total_frames
    }

    /// Number of permanently reserved frames.
    pub fn reserved_frame_count(&self) -> usize {
        let mut count = 0usize;
        for frame in 0..self.total_frames {
            if test_bit(&self.reserved, frame) {
                count += 1;
            }
        }
        count
    }
}

impl<const BITMAP_WORDS: usize> FrameSource for FrameAllocator<BITMAP_WORDS> {
    fn allocate_phys_frame(&mut self) -> Option<PhysAddr> {
        let index = self.allocate_frame()?;
        match checked_frame_to_phys(index) {
            Some(addr) => Some(addr),
            None => {
                // Never leak a frame if conversion to a valid physical address fails.
                let _ = self.free_frame(index);
                None
            }
        }
    }

    fn free_phys_frame(&mut self, frame: PhysAddr) -> Result<(), AllocError> {
        if !is_phys_aligned(frame) {
            return Err(AllocError::InvalidAlignment);
        }
        self.free_frame(phys_to_frame(frame))
    }
}

/// Deallocate a frame through a mutable allocator reference.
pub fn deallocate_frame<const BITMAP_WORDS: usize>(
    frames: &mut FrameAllocator<BITMAP_WORDS>,
    frame: usize,
) -> Result<(), AllocError> {
    frames.free_frame(frame)
}

fn kernel_frame_range(
    start: PhysAddr,
    end: PhysAddr,
) -> Result<Option<(usize, usize)>, AllocError> {
    if end.0 < start.0 {
        return Err(AllocError::InvalidMemoryMap);
    }
    if end.0 == start.0 {
        return Ok(None);
    }
    if end.0 > MAX_PHYS_ADDR {
        return Err(AllocError::InvalidAddress);
    }
    let start_frame = start.0 >> 12;
    let end_rounded = end
        .0
        .checked_add(PAGE_SIZE - 1)
        .ok_or(AllocError::InvalidAddress)?;
    let end_frame = end_rounded >> 12;
    if end_frame < start_frame {
        return Err(AllocError::InvalidMemoryMap);
    }
    Ok(Some((start_frame, end_frame)))
}

fn bit_word(frame: usize) -> (usize, u64) {
    (frame / 64, 1u64 << (frame % 64))
}

fn test_bit(bitmap: &[u64], frame: usize) -> bool {
    let (word, mask) = bit_word(frame);
    word < bitmap.len() && (bitmap[word] & mask) != 0
}

fn set_bit(bitmap: &mut [u64], frame: usize) {
    let (word, mask) = bit_word(frame);
    if word < bitmap.len() {
        bitmap[word] |= mask;
    }
}

fn clear_bit(bitmap: &mut [u64], frame: usize) {
    let (word, mask) = bit_word(frame);
    if word < bitmap.len() {
        bitmap[word] &= !mask;
    }
}

fn set_bit_range(bitmap: &mut [u64], start: usize, end: usize) {
    for frame in start..end {
        set_bit(bitmap, frame);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory_map::MemoryRegion;
    use crate::types::MemoryType;

    #[test]
    fn allocator_allocates_deterministic_frames_and_tracks_free_count() {
        let mut allocator = FrameAllocator::<4>::new(10).expect("capacity fits");
        assert_eq!(allocator.total_frame_count(), 10);
        assert_eq!(allocator.free_frame_count(), 10);
        assert_eq!(allocator.allocate_frame(), Some(0));
        assert_eq!(allocator.allocate_frame(), Some(1));
        assert_eq!(allocator.free_frame_count(), 8);
    }

    #[test]
    fn allocator_handles_partial_final_bitmap_word() {
        let mut allocator = FrameAllocator::<2>::new(70).expect("capacity fits");
        let mut last = None;
        for _ in 0..70 {
            last = allocator.allocate_frame();
            assert!(last.is_some());
        }
        assert_eq!(last, Some(69));
        assert!(allocator.allocate_frame().is_none());
        assert_eq!(allocator.free_frame_count(), 0);
    }

    #[test]
    fn allocator_detects_double_free_and_out_of_bounds() {
        let mut allocator = FrameAllocator::<1>::new(4).expect("capacity fits");
        let frame = allocator.allocate_frame().unwrap();
        assert_eq!(allocator.free_frame(frame), Ok(()));
        assert_eq!(allocator.free_frame(frame), Err(AllocError::DoubleFree));
        assert_eq!(allocator.free_frame(4), Err(AllocError::OutOfBounds));
        assert_eq!(allocator.free_frame_count(), 4);
    }

    #[test]
    fn allocator_init_from_map_reserves_and_skips_overlaps() {
        let regions = [
            MemoryRegion::new(PhysAddr(0x1000), 8 * 4096, MemoryType::Available),
            MemoryRegion::new(PhysAddr(0x3000), 4096, MemoryType::DeviceMemory),
        ];
        let mut allocator =
            FrameAllocator::<2>::from_memory_map(&regions, PhysAddr(0x1000), PhysAddr(0x2000))
                .expect("map fits");
        assert_eq!(allocator.total_frame_count(), 9);
        assert_eq!(allocator.free_frame_count(), 6);
        // Hole protection: frame 0 is a tracked hole not covered by any map
        // entry, so it is permanently reserved.
        assert_eq!(allocator.reserved_frame_count(), 3);
        assert!(allocator.is_frame_reserved(0));
        assert!(allocator.is_frame_reserved(1));
        assert!(allocator.is_frame_reserved(3));
        assert_eq!(allocator.free_frame(0), Err(AllocError::ReservedFrame));
        assert_eq!(allocator.free_frame(1), Err(AllocError::ReservedFrame));
        assert_eq!(allocator.free_frame(3), Err(AllocError::ReservedFrame));
        assert!(allocator.is_frame_free(2));
        assert!(allocator.is_frame_free(4));
    }

    #[test]
    fn allocator_init_from_map_rejects_capacity_overflow() {
        let regions = [MemoryRegion::new(
            PhysAddr(0),
            65 * 4096,
            MemoryType::Available,
        )];
        let mut allocator = FrameAllocator::<1>::new(4).expect("valid");
        assert_eq!(
            allocator.init_from_map(&regions, PhysAddr(0), PhysAddr(0)),
            Err(AllocError::CapacityExceeded)
        );
    }

    #[test]
    fn allocator_contiguous_allocation_respects_reserved_frames() {
        let regions = [
            MemoryRegion::new(PhysAddr(0), 8 * 4096, MemoryType::Available),
            MemoryRegion::new(PhysAddr(3 * 4096), 4096, MemoryType::DeviceMemory),
        ];
        let mut allocator =
            FrameAllocator::<1>::from_memory_map(&regions, PhysAddr(0), PhysAddr(0))
                .expect("map fits");
        assert_eq!(allocator.allocate_contiguous(3), Some(0));
        assert_eq!(allocator.allocate_contiguous(3), Some(4));
        assert_eq!(allocator.allocate_contiguous(1), Some(7));
        assert_eq!(allocator.allocate_contiguous(1), None);
    }
}
