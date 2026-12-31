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
    /// Frame index `i` corresponds to physical address `i * PAGE_SIZE`; the
    /// allocator tracks physical frame indices from zero through
    /// `capacity_frames() - 1` (with the default configuration: 262,144 frames
    /// covering the physical span `[0, 1 GiB)`). A memory map that only
    /// contains a small amount of usable RAM at a high physical address still
    /// requires frame indices up to that address to be tracked; a usable
    /// region whose end frame exceeds capacity fails with
    /// [`AllocError::CapacityExceeded`] rather than being clipped.
    ///
    /// All frames in the map's tracked span start unavailable. Only frames in
    /// [`crate::types::MemoryType::Available`] / [`crate::types::MemoryType::Usable`]
    /// regions that do not overlap a reserved region or the kernel image become
    /// allocatable. The tracked frame count is derived from the highest frame
    /// referenced by the map and the kernel image range.
    ///
    /// Frames within the tracked span that are not covered by any available
    /// region (unavailable map entries, inter-region gaps, or untracked holes)
    /// are permanently reserved, so [`Self::free_frame`] can never make them
    /// allocatable.
    ///
    /// The kernel image range `[kernel_start, kernel_end)` is rounded outward
    /// to whole 4 KiB frames and permanently reserved. Unavailable regions
    /// entirely above the allocator's capacity are ignored (they cannot be
    /// allocated anyway); unavailable regions that straddle the capacity
    /// boundary are clipped to the tracked span. An available region or kernel
    /// image that exceeds capacity returns [`AllocError::CapacityExceeded`].
    ///
    /// All validation occurs before any allocator state is mutated, so an
    /// error leaves a previously initialized allocator unchanged.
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

    #[test]
    fn allocator_default_capacity_and_storage_match_documented_values() {
        assert_eq!(DEFAULT_BITMAP_WORDS, 4096);
        assert_eq!(
            FrameAllocator::<DEFAULT_BITMAP_WORDS>::capacity_frames(),
            262_144
        );
        assert_eq!(
            FrameAllocator::<DEFAULT_BITMAP_WORDS>::capacity_frames() * PAGE_SIZE,
            1 << 30
        );
        assert_eq!(
            2 * DEFAULT_BITMAP_WORDS * core::mem::size_of::<u64>(),
            64 * 1024
        );
        assert_eq!(MAX_PHYS_ADDR, 1usize << 52);

        // Frame index 0 corresponds to physical address zero, and index 1 to
        // physical address PAGE_SIZE.
        let mut allocator = FrameAllocator::<DEFAULT_BITMAP_WORDS>::new(2).expect("fits");
        assert_eq!(allocator.allocate_frame(), Some(0));
        assert_eq!(
            FrameSource::allocate_phys_frame(&mut allocator),
            Some(PhysAddr(PAGE_SIZE))
        );
    }

    #[test]
    fn allocator_usable_region_ending_at_capacity_succeeds() {
        // A one-word allocator tracks exactly 64 frames. A usable region whose
        // end frame equals the capacity must initialize and track all frames.
        let full = [MemoryRegion::new(
            PhysAddr(0),
            64 * PAGE_SIZE,
            MemoryType::Available,
        )];
        let mut allocator = FrameAllocator::<1>::new(0).expect("empty allocator");
        assert_eq!(
            allocator.init_from_map(&full, PhysAddr(0), PhysAddr(0)),
            Ok(())
        );
        assert_eq!(allocator.total_frame_count(), 64);
        assert_eq!(allocator.free_frame_count(), 64);
        assert_eq!(allocator.reserved_frame_count(), 0);
        for expected in 0..64usize {
            assert_eq!(allocator.allocate_frame(), Some(expected));
        }
        assert_eq!(allocator.allocate_frame(), None);
        assert_eq!(allocator.free_frame_count(), 0);

        // A usable region starting above zero but ending exactly at capacity
        // tracks the whole span; the uncovered lower frames are holes and stay
        // permanently reserved.
        let upper = [MemoryRegion::new(
            PhysAddr(32 * PAGE_SIZE),
            32 * PAGE_SIZE,
            MemoryType::Available,
        )];
        let mut allocator = FrameAllocator::<1>::new(0).expect("empty allocator");
        assert_eq!(
            allocator.init_from_map(&upper, PhysAddr(0), PhysAddr(0)),
            Ok(())
        );
        assert_eq!(allocator.total_frame_count(), 64);
        assert_eq!(allocator.free_frame_count(), 32);
        assert_eq!(allocator.reserved_frame_count(), 32);
        assert!(allocator.is_frame_reserved(0));
        assert!(allocator.is_frame_reserved(31));
        assert!(!allocator.is_frame_reserved(32));
        assert!(allocator.is_frame_free(32));
        assert_eq!(allocator.allocate_frame(), Some(32));
    }

    #[test]
    fn allocator_usable_region_starting_at_capacity_is_rejected() {
        let at_capacity = [MemoryRegion::new(
            PhysAddr(64 * PAGE_SIZE),
            PAGE_SIZE,
            MemoryType::Available,
        )];
        let mut allocator = FrameAllocator::<1>::new(0).expect("empty allocator");
        assert_eq!(
            allocator.init_from_map(&at_capacity, PhysAddr(0), PhysAddr(0)),
            Err(AllocError::CapacityExceeded)
        );
        assert_eq!(allocator.total_frame_count(), 0);
        assert_eq!(allocator.free_frame_count(), 0);
        assert_eq!(allocator.free_frame(0), Err(AllocError::OutOfBounds));
        assert_eq!(allocator.allocate_frame(), None);
    }

    #[test]
    fn allocator_usable_region_starting_above_capacity_is_rejected() {
        let above = [MemoryRegion::new(
            PhysAddr(100 * PAGE_SIZE),
            4 * PAGE_SIZE,
            MemoryType::Available,
        )];
        let mut allocator = FrameAllocator::<1>::new(0).expect("empty allocator");
        assert_eq!(
            allocator.init_from_map(&above, PhysAddr(0), PhysAddr(0)),
            Err(AllocError::CapacityExceeded)
        );
        assert_eq!(allocator.total_frame_count(), 0);
        assert_eq!(allocator.free_frame_count(), 0);
        assert_eq!(allocator.free_frame(100), Err(AllocError::OutOfBounds));
        assert_eq!(allocator.allocate_frame(), None);
    }

    #[test]
    fn allocator_usable_region_crossing_capacity_is_rejected() {
        let crossing = [MemoryRegion::new(
            PhysAddr(60 * PAGE_SIZE),
            8 * PAGE_SIZE,
            MemoryType::Available,
        )];
        let mut allocator = FrameAllocator::<1>::new(0).expect("empty allocator");
        assert_eq!(
            allocator.init_from_map(&crossing, PhysAddr(0), PhysAddr(0)),
            Err(AllocError::CapacityExceeded)
        );
        // The region must not be silently clipped to produce a partial span.
        assert_eq!(allocator.total_frame_count(), 0);
        assert_eq!(allocator.free_frame_count(), 0);
        assert!(!allocator.is_frame_free(60));
        assert_eq!(allocator.free_frame(60), Err(AllocError::OutOfBounds));
        assert_eq!(allocator.allocate_frame(), None);
    }

    #[test]
    fn allocator_unavailable_region_above_capacity_is_handled_safely() {
        // An unavailable region entirely above capacity is ignored and does not
        // extend the tracked span or become allocatable.
        let above = [
            MemoryRegion::new(PhysAddr(0), 8 * PAGE_SIZE, MemoryType::Available),
            MemoryRegion::new(
                PhysAddr(100 * PAGE_SIZE),
                4 * PAGE_SIZE,
                MemoryType::DeviceMemory,
            ),
        ];
        let mut allocator = FrameAllocator::<1>::new(0).expect("empty allocator");
        assert_eq!(
            allocator.init_from_map(&above, PhysAddr(0), PhysAddr(0)),
            Ok(())
        );
        assert_eq!(allocator.total_frame_count(), 8);
        assert_eq!(allocator.free_frame_count(), 8);
        assert_eq!(allocator.reserved_frame_count(), 0);
        assert_eq!(allocator.allocate_frame(), Some(0));
        assert_eq!(allocator.free_frame(8), Err(AllocError::OutOfBounds));
        assert_eq!(allocator.free_frame(100), Err(AllocError::OutOfBounds));

        // An unavailable region straddling the capacity boundary extends the
        // tracked span to exactly the capacity and is clipped there.
        let straddling = [
            MemoryRegion::new(PhysAddr(0), 8 * PAGE_SIZE, MemoryType::Available),
            MemoryRegion::new(
                PhysAddr(60 * PAGE_SIZE),
                8 * PAGE_SIZE,
                MemoryType::Reserved,
            ),
        ];
        let mut allocator = FrameAllocator::<1>::new(0).expect("empty allocator");
        assert_eq!(
            allocator.init_from_map(&straddling, PhysAddr(0), PhysAddr(0)),
            Ok(())
        );
        assert_eq!(allocator.total_frame_count(), 64);
        assert_eq!(allocator.free_frame_count(), 8);
        assert_eq!(allocator.reserved_frame_count(), 56);
        assert!(allocator.is_frame_reserved(8));
        assert!(allocator.is_frame_reserved(60));
        assert!(allocator.is_frame_reserved(63));
        assert!(allocator.is_frame_free(0));
        assert!(allocator.is_frame_free(7));
        assert!(!allocator.is_frame_free(8));
        assert_eq!(allocator.free_frame(60), Err(AllocError::ReservedFrame));
        assert_eq!(allocator.free_frame(8), Err(AllocError::ReservedFrame));
    }

    #[test]
    fn allocator_fragmented_map_reserves_gaps_and_unavailable_types() {
        // Available [0,8), uncovered hole [8,16), Available [16,24),
        // Reserved [24,32).
        let regions = [
            MemoryRegion::new(PhysAddr(0), 8 * PAGE_SIZE, MemoryType::Available),
            MemoryRegion::new(PhysAddr(16 * PAGE_SIZE), 8 * PAGE_SIZE, MemoryType::Usable),
            MemoryRegion::new(
                PhysAddr(24 * PAGE_SIZE),
                8 * PAGE_SIZE,
                MemoryType::Reserved,
            ),
        ];
        let mut allocator = FrameAllocator::<1>::new(0).expect("empty allocator");
        assert_eq!(
            allocator.init_from_map(&regions, PhysAddr(0), PhysAddr(0)),
            Ok(())
        );
        assert_eq!(allocator.total_frame_count(), 32);
        assert_eq!(allocator.free_frame_count(), 16);
        assert_eq!(allocator.reserved_frame_count(), 16);
        for frame in [8usize, 9, 15, 24, 25, 31] {
            assert!(
                allocator.is_frame_reserved(frame),
                "frame {frame} must be reserved"
            );
            assert!(!allocator.is_frame_free(frame));
            assert_eq!(allocator.free_frame(frame), Err(AllocError::ReservedFrame));
        }
        assert!(allocator.is_frame_free(0));
        assert!(allocator.is_frame_free(7));
        assert!(allocator.is_frame_free(16));
        assert!(allocator.is_frame_free(23));
        assert_eq!(allocator.allocate_contiguous(8), Some(0));
        assert_eq!(allocator.allocate_contiguous(8), Some(16));
        assert_eq!(allocator.free_frame_count(), 0);
        assert_eq!(allocator.allocate_frame(), None);

        // Every non-available memory type must remain non-allocatable.
        let unavailable_types = [
            MemoryType::Reserved,
            MemoryType::AcpiReclaimable,
            MemoryType::AcpiNvs,
            MemoryType::BadMemory,
            MemoryType::BootloaderReclaimable,
            MemoryType::ExecutableAndModules,
            MemoryType::Framebuffer,
            MemoryType::ReservedMapped,
            MemoryType::DeviceMemory,
            MemoryType::Unknown(42),
        ];
        for (index, ty) in unavailable_types.into_iter().enumerate() {
            // Place each non-available region inside the 64-frame capacity:
            // [8 + 4*index, 12 + 4*index), ending at frame 48 at most.
            let start = 8 + index * 4;
            let end = start + 4;
            let regions = [
                MemoryRegion::new(PhysAddr(0), 8 * PAGE_SIZE, MemoryType::Usable),
                MemoryRegion::new(PhysAddr(start * PAGE_SIZE), 4 * PAGE_SIZE, ty),
            ];
            let mut allocator = FrameAllocator::<1>::new(0).expect("empty allocator");
            assert_eq!(
                allocator.init_from_map(&regions, PhysAddr(0), PhysAddr(0)),
                Ok(()),
                "memory type {ty:?} must initialize"
            );
            assert_eq!(allocator.total_frame_count(), end);
            assert_eq!(allocator.free_frame_count(), 8);
            // [0, 8) is usable; [8, start) are holes and [start, end) is the
            // typed non-available region. Together [8, end) is reserved.
            assert_eq!(allocator.reserved_frame_count(), end - 8);
            for frame in 8..end {
                assert!(
                    allocator.is_frame_reserved(frame),
                    "memory type {ty:?} frame {frame} must be reserved"
                );
                assert!(!allocator.is_frame_free(frame));
                assert_eq!(
                    allocator.free_frame(frame),
                    Err(AllocError::ReservedFrame),
                    "memory type {ty:?} frame {frame}"
                );
            }
            let mut allocated = 0usize;
            while let Some(frame) = allocator.allocate_frame() {
                assert!(frame < 8, "memory type {ty:?} allocated frame {frame}");
                allocated += 1;
            }
            assert_eq!(allocated, 8);
        }
    }

    #[test]
    fn allocator_allocates_immediately_below_capacity_boundary() {
        // Usable frames 56..64 end exactly at the 64-frame capacity. Frames
        // 0..56 are holes and must remain unavailable.
        let regions = [MemoryRegion::new(
            PhysAddr(56 * PAGE_SIZE),
            8 * PAGE_SIZE,
            MemoryType::Available,
        )];
        let mut allocator = FrameAllocator::<1>::new(0).expect("empty allocator");
        assert_eq!(
            allocator.init_from_map(&regions, PhysAddr(0), PhysAddr(0)),
            Ok(())
        );
        assert_eq!(allocator.total_frame_count(), 64);
        assert_eq!(allocator.free_frame_count(), 8);
        assert_eq!(allocator.reserved_frame_count(), 56);
        assert!(allocator.is_frame_reserved(55));
        assert!(!allocator.is_frame_reserved(56));
        assert_eq!(allocator.allocate_frame(), Some(56));
        assert_eq!(allocator.allocate_contiguous(7), Some(57));
        assert_eq!(allocator.allocate_frame(), None);
        assert_eq!(allocator.free_frame_count(), 0);
        assert_eq!(allocator.free_frame(64), Err(AllocError::OutOfBounds));

        // Release and reallocate the top boundary frame.
        assert_eq!(allocator.free_frame(63), Ok(()));
        assert_eq!(allocator.free_frame(63), Err(AllocError::DoubleFree));
        assert_eq!(allocator.allocate_frame(), Some(63));
        assert_eq!(allocator.allocate_frame(), None);
        // Hole frames remain permanently non-free.
        assert_eq!(allocator.free_frame(0), Err(AllocError::ReservedFrame));
    }

    #[test]
    fn allocator_free_rejects_outside_capacity_and_untracked_frames() {
        let mut allocator = FrameAllocator::<1>::new(4).expect("capacity fits");
        assert_eq!(allocator.free_frame(4), Err(AllocError::OutOfBounds));
        assert_eq!(allocator.free_frame(63), Err(AllocError::OutOfBounds));
        assert_eq!(
            allocator.free_frame(usize::MAX),
            Err(AllocError::OutOfBounds)
        );
        assert_eq!(allocator.free_frame(0), Err(AllocError::DoubleFree));
        assert_eq!(allocator.allocate_frame(), Some(0));
        assert_eq!(allocator.free_frame(0), Ok(()));
        assert_eq!(allocator.free_frame(0), Err(AllocError::DoubleFree));

        // With a small tracked span, frames inside bitmap capacity but outside
        // total_frames are rejected as out of bounds.
        let regions = [MemoryRegion::new(
            PhysAddr(0),
            2 * PAGE_SIZE,
            MemoryType::Available,
        )];
        assert_eq!(
            allocator.init_from_map(&regions, PhysAddr(0), PhysAddr(0)),
            Ok(())
        );
        assert_eq!(allocator.total_frame_count(), 2);
        assert_eq!(allocator.free_frame(2), Err(AllocError::OutOfBounds));
        assert_eq!(allocator.free_frame(63), Err(AllocError::OutOfBounds));
        assert_eq!(
            allocator.free_frame(usize::MAX / PAGE_SIZE),
            Err(AllocError::OutOfBounds)
        );
        assert!(allocator.is_frame_allocated(2));
        assert!(!allocator.is_frame_free(2));
        assert!(!allocator.is_frame_reserved(2));
    }

    #[test]
    fn allocator_rejects_overflowing_and_malformed_ranges() {
        let mut allocator = FrameAllocator::<1>::new(0).expect("empty allocator");

        let unaligned_base = [MemoryRegion::new(
            PhysAddr(1),
            PAGE_SIZE,
            MemoryType::Available,
        )];
        assert_eq!(
            allocator.init_from_map(&unaligned_base, PhysAddr(0), PhysAddr(0)),
            Err(AllocError::InvalidAlignment)
        );

        let unaligned_length = [MemoryRegion::new(
            PhysAddr(0),
            PAGE_SIZE + 1,
            MemoryType::Available,
        )];
        assert_eq!(
            allocator.init_from_map(&unaligned_length, PhysAddr(0), PhysAddr(0)),
            Err(AllocError::InvalidAlignment)
        );

        let usize_overflow = [MemoryRegion::new(
            PhysAddr(usize::MAX & !(PAGE_SIZE - 1)),
            PAGE_SIZE,
            MemoryType::Available,
        )];
        assert_eq!(
            allocator.init_from_map(&usize_overflow, PhysAddr(0), PhysAddr(0)),
            Err(AllocError::InvalidAddress)
        );

        let above_max_phys = [MemoryRegion::new(
            PhysAddr(MAX_PHYS_ADDR - PAGE_SIZE),
            2 * PAGE_SIZE,
            MemoryType::Available,
        )];
        assert_eq!(
            allocator.init_from_map(&above_max_phys, PhysAddr(0), PhysAddr(0)),
            Err(AllocError::InvalidAddress)
        );

        let valid = [MemoryRegion::new(
            PhysAddr(0),
            8 * PAGE_SIZE,
            MemoryType::Available,
        )];
        assert_eq!(
            allocator.init_from_map(&valid, PhysAddr(5 * PAGE_SIZE), PhysAddr(4 * PAGE_SIZE)),
            Err(AllocError::InvalidMemoryMap)
        );
        assert_eq!(
            allocator.init_from_map(&valid, PhysAddr(0), PhysAddr(MAX_PHYS_ADDR + PAGE_SIZE)),
            Err(AllocError::InvalidAddress)
        );
        assert_eq!(
            allocator.init_from_map(&valid, PhysAddr(0), PhysAddr(65 * PAGE_SIZE)),
            Err(AllocError::CapacityExceeded)
        );

        // Every failed call left the allocator unchanged and empty.
        assert_eq!(allocator.total_frame_count(), 0);
        assert_eq!(allocator.free_frame_count(), 0);
        assert_eq!(allocator.reserved_frame_count(), 0);
        assert_eq!(allocator.allocate_frame(), None);
    }

    #[test]
    fn allocator_failed_reinitialization_preserves_previous_state() {
        let initial_regions = [
            MemoryRegion::new(PhysAddr(0), 8 * PAGE_SIZE, MemoryType::Available),
            MemoryRegion::new(PhysAddr(8 * PAGE_SIZE), 4 * PAGE_SIZE, MemoryType::Reserved),
        ];
        let mut allocator = FrameAllocator::<1>::new(0).expect("empty allocator");
        assert_eq!(
            allocator.init_from_map(&initial_regions, PhysAddr(0), PhysAddr(0)),
            Ok(())
        );
        assert_eq!(allocator.allocate_frame(), Some(0));
        assert_eq!(allocator.allocate_frame(), Some(1));
        assert_eq!(allocator.total_frame_count(), 12);
        assert_eq!(allocator.free_frame_count(), 6);
        assert_eq!(allocator.reserved_frame_count(), 4);

        let mut snapshot = [(false, false, false); 64];
        for (frame, entry) in snapshot.iter_mut().enumerate() {
            *entry = (
                allocator.is_frame_free(frame),
                allocator.is_frame_allocated(frame),
                allocator.is_frame_reserved(frame),
            );
        }

        // Crossing capacity.
        let crossing = [MemoryRegion::new(
            PhysAddr(60 * PAGE_SIZE),
            8 * PAGE_SIZE,
            MemoryType::Available,
        )];
        assert_eq!(
            allocator.init_from_map(&crossing, PhysAddr(0), PhysAddr(0)),
            Err(AllocError::CapacityExceeded)
        );
        // Malformed alignment.
        let malformed = [MemoryRegion::new(
            PhysAddr(1),
            PAGE_SIZE,
            MemoryType::Available,
        )];
        assert_eq!(
            allocator.init_from_map(&malformed, PhysAddr(0), PhysAddr(0)),
            Err(AllocError::InvalidAlignment)
        );
        // Invalid kernel range.
        let valid = [MemoryRegion::new(
            PhysAddr(0),
            8 * PAGE_SIZE,
            MemoryType::Available,
        )];
        assert_eq!(
            allocator.init_from_map(&valid, PhysAddr(2 * PAGE_SIZE), PhysAddr(PAGE_SIZE)),
            Err(AllocError::InvalidMemoryMap)
        );
        // Overflowing region.
        let overflow = [MemoryRegion::new(
            PhysAddr(usize::MAX & !(PAGE_SIZE - 1)),
            PAGE_SIZE,
            MemoryType::Available,
        )];
        assert_eq!(
            allocator.init_from_map(&overflow, PhysAddr(0), PhysAddr(0)),
            Err(AllocError::InvalidAddress)
        );
        // Kernel image above capacity.
        assert_eq!(
            allocator.init_from_map(&valid, PhysAddr(0), PhysAddr(65 * PAGE_SIZE)),
            Err(AllocError::CapacityExceeded)
        );

        assert_eq!(allocator.total_frame_count(), 12);
        assert_eq!(allocator.free_frame_count(), 6);
        assert_eq!(allocator.reserved_frame_count(), 4);
        for (frame, expected) in snapshot.iter().enumerate() {
            let actual = (
                allocator.is_frame_free(frame),
                allocator.is_frame_allocated(frame),
                allocator.is_frame_reserved(frame),
            );
            assert_eq!(*expected, actual, "state changed for frame {frame}");
        }
        // Allocator remains usable after the failed attempts.
        assert_eq!(allocator.allocate_frame(), Some(2));
    }

    #[test]
    fn allocator_reinitialization_replaces_previous_state() {
        let first = [
            MemoryRegion::new(PhysAddr(0), 8 * PAGE_SIZE, MemoryType::Available),
            MemoryRegion::new(
                PhysAddr(8 * PAGE_SIZE),
                8 * PAGE_SIZE,
                MemoryType::DeviceMemory,
            ),
        ];
        let mut allocator = FrameAllocator::<1>::new(0).expect("empty allocator");
        assert_eq!(
            allocator.init_from_map(&first, PhysAddr(0), PhysAddr(0)),
            Ok(())
        );
        assert_eq!(allocator.total_frame_count(), 16);
        assert_eq!(allocator.free_frame_count(), 8);
        assert_eq!(allocator.reserved_frame_count(), 8);
        assert_eq!(allocator.allocate_frame(), Some(0));

        // Reinitializing with a map covering only the upper half must discard
        // the previous frame-0 availability and treat lower frames as holes.
        let second = [MemoryRegion::new(
            PhysAddr(8 * PAGE_SIZE),
            8 * PAGE_SIZE,
            MemoryType::Available,
        )];
        assert_eq!(
            allocator.init_from_map(&second, PhysAddr(0), PhysAddr(0)),
            Ok(())
        );
        assert_eq!(allocator.total_frame_count(), 16);
        assert_eq!(allocator.free_frame_count(), 8);
        assert_eq!(allocator.reserved_frame_count(), 8);
        assert!(allocator.is_frame_reserved(0));
        assert_eq!(allocator.free_frame(0), Err(AllocError::ReservedFrame));
        assert!(allocator.is_frame_free(8));
        assert_eq!(allocator.allocate_frame(), Some(8));
    }

    #[test]
    fn allocator_adjacent_usable_and_reserved_region_boundaries() {
        let regions = [
            MemoryRegion::new(PhysAddr(0), 4 * PAGE_SIZE, MemoryType::Available),
            MemoryRegion::new(
                PhysAddr(4 * PAGE_SIZE),
                4 * PAGE_SIZE,
                MemoryType::Available,
            ),
            MemoryRegion::new(PhysAddr(8 * PAGE_SIZE), 4 * PAGE_SIZE, MemoryType::Reserved),
            MemoryRegion::new(
                PhysAddr(12 * PAGE_SIZE),
                4 * PAGE_SIZE,
                MemoryType::Available,
            ),
        ];
        let mut allocator = FrameAllocator::<1>::new(0).expect("empty allocator");
        assert_eq!(
            allocator.init_from_map(&regions, PhysAddr(0), PhysAddr(0)),
            Ok(())
        );
        assert_eq!(allocator.total_frame_count(), 16);
        assert_eq!(allocator.free_frame_count(), 12);
        assert_eq!(allocator.reserved_frame_count(), 4);
        // Adjacent usable descriptors form one contiguous run.
        assert_eq!(allocator.allocate_contiguous(8), Some(0));
        assert_eq!(allocator.allocate_contiguous(4), Some(12));
        assert_eq!(allocator.free_frame_count(), 0);
        assert_eq!(allocator.allocate_frame(), None);
        // Release across the descriptor boundary and the reserved boundary.
        assert_eq!(allocator.free_frame(3), Ok(()));
        assert_eq!(allocator.free_frame(4), Ok(()));
        assert_eq!(allocator.free_frame(7), Ok(()));
        assert_eq!(allocator.free_frame(8), Err(AllocError::ReservedFrame));
        assert_eq!(allocator.allocate_frame(), Some(3));
        assert_eq!(allocator.allocate_frame(), Some(4));
        assert_eq!(allocator.allocate_frame(), Some(7));
        assert_eq!(allocator.allocate_frame(), None);
    }

    #[test]
    fn allocator_accepts_zero_length_regions_and_empty_map() {
        let zero_length = [
            MemoryRegion::new(PhysAddr(0), 0, MemoryType::Available),
            MemoryRegion::new(PhysAddr(MAX_PHYS_ADDR - PAGE_SIZE), 0, MemoryType::Reserved),
        ];
        let mut allocator = FrameAllocator::<1>::new(0).expect("empty allocator");
        assert_eq!(
            allocator.init_from_map(&zero_length, PhysAddr(0), PhysAddr(0)),
            Ok(())
        );
        assert_eq!(allocator.total_frame_count(), 0);
        assert_eq!(allocator.free_frame_count(), 0);
        assert_eq!(allocator.reserved_frame_count(), 0);
        assert_eq!(allocator.allocate_frame(), None);

        assert_eq!(
            allocator.init_from_map(&[], PhysAddr(0), PhysAddr(0)),
            Ok(())
        );
        assert_eq!(allocator.total_frame_count(), 0);
        assert_eq!(allocator.allocate_frame(), None);
    }

    #[test]
    fn allocator_kernel_reservation_at_capacity_boundary() {
        let regions = [MemoryRegion::new(
            PhysAddr(0),
            64 * PAGE_SIZE,
            MemoryType::Available,
        )];
        let mut allocator = FrameAllocator::<1>::new(0).expect("empty allocator");
        assert_eq!(
            allocator.init_from_map(&regions, PhysAddr(60 * PAGE_SIZE), PhysAddr(64 * PAGE_SIZE)),
            Ok(())
        );
        assert_eq!(allocator.total_frame_count(), 64);
        assert_eq!(allocator.free_frame_count(), 60);
        assert_eq!(allocator.reserved_frame_count(), 4);
        for frame in 60..64 {
            assert!(allocator.is_frame_reserved(frame));
            assert_eq!(allocator.free_frame(frame), Err(AllocError::ReservedFrame));
        }
        assert!(allocator.is_frame_free(59));
        assert_eq!(allocator.allocate_frame(), Some(0));

        // A kernel image extending past capacity is rejected without mutation.
        let mut other = FrameAllocator::<1>::new(0).expect("empty allocator");
        assert_eq!(
            other.init_from_map(&regions, PhysAddr(60 * PAGE_SIZE), PhysAddr(65 * PAGE_SIZE)),
            Err(AllocError::CapacityExceeded)
        );
        assert_eq!(other.total_frame_count(), 0);
        assert_eq!(other.allocate_frame(), None);
    }
}
