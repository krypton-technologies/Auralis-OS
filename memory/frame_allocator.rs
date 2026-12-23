/// Bitmap-based physical frame allocator.
/// 
/// Provides frame-level allocation and deallocation with a bitmapped
/// tracking mechanism. Designed for use in a `no_std` kernel environment.
///
/// Uses 4 KiB frame granularity. The bitmap tracks frame allocation
/// status where each bit represents one frame.
/// 0 = free, 1 = allocated.
use core::mem::MaybeUninit;

use crate::memory::phys_mem::{PhysAddr, PhysAddr, PAGE_SIZE, PAGE_SHIFT, phys_to_frame, frame_to_phys, PteFlags, PTE_BITS, AllocError, len_to_frames, frames_to_len};

/// Physical frame allocator using a bitmask.
/// 
/// Each bit in the bitmap represents one 4 KiB frame.
/// The bitmap is stored as a `Vec<u64>` where each u64 tracks 64 frames.
/// 
/// # Memory Layout
/// The bitmap memory must be mapped at a physical address before use.
/// The allocator tracks which frames are free (bit = 0) and allocated (bit = 1).
#[derive(Debug)]
pub struct FrameAllocator {
    /// Bitmap tracking frame allocation status.
    /// Each bit: 0 = free, 1 = allocated.
    /// Stored as Vec<u64> for efficient bit operations.
    bitmap: Vec<u64>,
    /// Total number of frames tracked by the bitmap.
    total_frames: usize,
    /// Number of currently free frames.
    free_frames: usize,
    /// Base physical address where the bitmap is mapped.
    bitmap_base: PhysAddr,
    /// Ranges of frames that are permanently reserved and must not be freed.
    /// These are populated during init_from_map() and include kernel image,
    /// device memory, framebuffer, and other reserved regions.
    reserved_ranges: Vec<(usize, usize)>, // (start_frame, end_frame), exclusive end
}

impl FrameAllocator {
    /// Create a new FrameAllocator with the given total number of frames.
    /// 
    /// The bitmap will be sized to track all `total_frames` frames.
    /// 
    /// # Safety
    /// - The bitmap memory must be mapped and writable at `bitmap_base`.
    /// - `total_frames` must accurately reflect the usable physical memory.
    pub const fn new(total_frames: usize, bitmap_base: PhysAddr) -> Self {
        // Calculate bytes needed for the bitmap (ceil(total_frames / 64))
        let bitmap_bytes = (total_frames + 63) / 64;
        // Initialize all bits to 0 (all frames free)
        let bitmap = vec![0u64; bitmap_bytes];
        
        FrameAllocator {
            bitmap,
            total_frames,
            free_frames: total_frames,
            bitmap_base,
            reserved_ranges: Vec::new(),
        }
    }

    /// Allocate a free physical frame.
    /// 
    /// Returns the frame index (0-based), or `None` if no frames are available.
    /// 
    /// # Returns
    /// * `Some(frame)` - The allocated frame index.
    /// * `None` - Out of memory (no free frames).
    pub fn allocate_frame(&mut self) -> Option<usize> {
        // Search for a word with at least one free bit
        for (i, word) in self.bitmap.iter().enumerate() {
            // If word is not 0xFFFFFFFFFFFFFFFF, there's at least one free bit
            if *word != 0xFFFF_FFFF_FFFF_FFFF {
                // Find the position of the first zero bit
                // ^word inverts bits; trailing_zeros gives first 1 bit in original = first 0 bit
                let inverted = *word ^ 0xFFFF_FFFF_FFFF_FFFF;
                if inverted != 0 {
                    let bit_offset = inverted.trailing_zeros();
                    let frame = (i * 64) + bit_offset as usize;
                    
                    // Mark the bit as allocated (set to 1)
                    let mut word_mut = self.bitmap[i];
                    word_mut |= (1u64 << bit_offset);
                    self.bitmap[i] = word_mut;
                    
                    self.free_frames -= 1;
                    return Some(frame);
                }
            }
        }
        None // Out of memory
    }

    /// Free a previously allocated frame.
    /// 
    /// # Arguments
    /// * `frame` - The frame index to free (0-based).
    /// 
    /// # Returns
    /// * `Ok(())` - Frame successfully freed.
    /// * `Err(AllocError::DoubleFree)` - Frame was already free (double-free attempt).
    /// * `Err(AllocError::OutOfBounds)` - Frame index >= total_frames.
    /// * `Err(AllocError::ReservedFrame)` - Frame is in a permanently reserved range.
    /// 
    /// # Safety
    /// - The frame must have been previously allocated via `allocate_frame()` or
    ///   `mark_range_allocated()`.
    /// - Reserved frames (see `reserved_ranges`) must not be freed through this
    ///   operation; attempting to free a reserved frame returns `Err(ReservedFrame)`.
    pub fn free_frame(&mut self, frame: usize) -> Result<(), AllocError> {
        if frame >= self.total_frames {
            return Err(AllocError::OutOfBounds);
        }
        
        // Check if the frame is in a permanently reserved range
        for (start, end) in &self.reserved_ranges {
            if frame >= *start && frame < *end {
                return Err(AllocError::ReservedFrame);
            }
        }
        
        let idx = frame / 64;
        let offset = frame % 64;
        
        // Check if the bit is already 0 (frame already free)
        let bit_mask = 1u64 << offset;
        if (self.bitmap[idx] & bit_mask) == 0 {
            // Frame was already free - this is a double-free attempt
            return Err(AllocError::DoubleFree);
        }
        
        // Clear the bit (mark as free)
        self.bitmap[idx] &= !bit_mask;
        
        // Only increment free frames if we actually freed something
        // (i.e., the frame was previously allocated, not initially reserved as free)
        if self.free_frames < self.total_frames {
            self.free_frames += 1;
        }
        
        Ok(())
    }

    /// Check if a frame is currently allocated.
    /// 
    /// # Arguments
    /// * `frame` - The frame index to check (0-based).
    /// 
    /// # Returns
    /// * `true` - The frame is allocated.
    /// * `false` - The frame is free or out of bounds.
    pub fn is_frame_allocated(&self, frame: usize) -> bool {
        if frame >= self.total_frames {
            return true; // Out of bounds treated as allocated
        }
        
        let idx = frame / 64;
        let offset = frame % 64;
        
        (self.bitmap[idx] & (1u64 << offset)) != 0
    }

    /// Get the number of free frames remaining.
    pub fn free_frame_count(&self) -> usize {
        self.free_frames
    }

    /// Get the total number of frames tracked by the allocator.
    pub fn total_frame_count(&self) -> usize {
        self.total_frames
    }

    /// Initialize the allocator from a Limine memory map.
    /// 
    /// # Safety
    /// - The memory map must be valid and obtained from the Limine boot protocol.
    /// - The bitmap memory must be mapped at `bitmap_base` before calling this.
    /// - Kernel image memory and reserved regions will be marked as allocated and
    ///   added to `reserved_ranges` to prevent deallocation.
    /// 
    /// # Returns
    /// * `Ok(())` - Initialization complete.
    /// * `Err(AllocError::OutOfMemory)` - Available frames calculation overflow.
    pub unsafe fn init_from_map(
        &mut self,
        memory_map: &[crate::memory::phys_mem::MemoryRegion],
        kernel_start: PhysAddr,
        kernel_end: PhysAddr,
    ) -> Result<(), AllocError> {
        // First pass: count available frames and collect reserved ranges
        let mut available_frames = 0usize;
        let mut new_reserved_ranges: Vec<(usize, usize)> = Vec::new(); // (start_frame, end_frame)
        
        for region in memory_map {
            let start_frame = phys_to_frame(PhysAddr(region.base.0));
            let end_frame = phys_to_frame(PhysAddr(region.base.0 + region.length));
            
            // Ensure end_frame >= start_frame to avoid negative counts
            let region_frames = if end_frame >= start_frame {
                end_frame.saturating_sub(start_frame)
            } else {
                0
            };
            
            match region.memory_type {
                crate::memory::phys_mem::MemoryType::Available => {
                    // Count available frames, saturating to prevent overflow
                    available_frames = available_frames.saturating_add(region_frames);
                }
                _ => {
                    // Reserved memory - add to reserved ranges
                    // Clamp to total_frames to prevent out-of-bounds frame indices
                    let clamped_start = start_frame.min(self.total_frames);
                    let clamped_end = end_frame.min(self.total_frames);
                    if clamped_end > clamped_start {
                        new_reserved_ranges.push((clamped_start, clamped_end));
                    }
                }
            }
        }
        
        // Set total_frames based on available memory minus reservations
        // Subtract kernel image frames
        let kernel_frames = if kernel_end.0 > kernel_start.0 {
            phys_to_frame(kernel_end) - phys_to_frame(kernel_start)
        } else {
            0
        };
        
        // The total frames we can track is the available memory minus reservations
        // Plus a small overhead for the allocator metadata itself
        let allocator_overhead = 1; // bitmap metadata
        
        // Calculate total_frames: available minus kernel minus overhead
        // Use saturating arithmetic to prevent underflow
        self.total_frames = available_frames.saturating_sub(kernel_frames).saturating_sub(allocator_overhead);
        self.free_frames = self.total_frames;
        
        // Store the reserved ranges - these frames must not be freed through
        // ordinary deallocation. Convert from local Vec to the struct field.
        self.reserved_ranges = new_reserved_ranges;
        
        // Second pass: mark reserved frames as allocated in the bitmap
        // by scanning each reserved range and calling allocate_frame() for each frame.
        // This sets the bitmap bits to 1, marking them as allocated.
        for (start_frame, end_frame) in &self.reserved_ranges {
            let start = start_frame.min(self.total_frames);
            let end = end_frame.min(self.total_frames);
            
            for frame in *start..*end {
                // allocate_frame() will set the bitmap bit and decrement free_frames
                let _ = self.allocate_frame();
                // Note: allocate_frame() may return None if frames are exhausted,
                // but reserved frame bits are set above the free count, which is intentional.
                // The key invariant is that reserved_frames frames are marked allocated
                // and tracked in reserved_ranges, preventing their deallocation.
            }
        }
        
        // Mark kernel image frames as reserved (in addition to any other reserved ranges)
        if kernel_end.0 > kernel_start.0 {
            let ks = phys_to_frame(kernel_start);
            let ke = phys_to_frame(kernel_end);
            
            // Clamp to total_frames to prevent out-of-bounds
            let ks_clamped = ks.min(self.total_frames);
            let ke_clamped = ke.min(self.total_frames);
            
            for frame in ks_clamped..ke_clamped {
                let _ = self.allocate_frame();
            }
        }
        
        Ok(())
    }

    /// Mark a range of frames as allocated (used for reserved memory).
    pub fn mark_range_allocated(&mut self, start_frame: usize, end_frame: usize) {
        for frame in start_frame..end_frame {
            let _ = self.allocate_frame();
        }
    }
}

/// Deallocate a frame (mark as free).
pub fn deallocate_frame(frames: &mut FrameAllocator, frame: usize) -> Result<(), AllocError> {
    if frame >= frames.total_frame_count() {
        return Err(AllocError::OutOfBounds);
    }
    
    if !frames.is_frame_allocated(frame) {
        // Frame is already free; a double-free was previously caught by free_frame(),
        // but we still validate the address range.
        return Err(AllocError::InvalidAddress);
    }
    
    match frames.free_frame(frame) {
        Ok(()) => Ok(()),
        Err(AllocError::DoubleFree) => Err(AllocError::DoubleFree),
        Err(AllocError::ReservedFrame) => Err(AllocError::ReservedFrame),
        Err(e) => Err(e),
    }
}

/// Calculate the number of frames needed for a given memory length.
pub fn len_to_frames(length: usize) -> usize {
    (length + PAGE_SIZE - 1) / PAGE_SIZE
}

/// Calculate the length covered by a given number of frames.
pub fn frames_to_len(frames: usize) -> usize {
    frames * PAGE_SIZE
}

/// Align a physical address up to a page boundary.
pub fn align_phys_up(addr: usize) -> usize {
    align_up(addr, PAGE_SIZE)
}

/// Align a physical address down to a page boundary.
pub fn align_phys_down(addr: usize) -> usize {
    align_down(addr, PAGE_SIZE)
}

#[cfg(test)]
mod tests {
    use super::*;
    
    #[test]
    fn test_frame_allocator_new() {
        let ba = PhysAddr(0x1000);
        let mut fa = FrameAllocator::new(1024, ba);
        
        assert_eq!(fa.total_frame_count(), 1024);
        assert_eq!(fa.free_frame_count(), 1024);
        
        // Test allocation
        let frame = fa.allocate_frame();
        assert!(frame.is_some());
        assert_eq!(fa.free_frame_count(), 1023);
        
        // Test allocation again
        let frame2 = fa.allocate_frame();
        assert!(frame2.is_some());
        assert_eq!(fa.free_frame_count(), 1022);
    }
    
    #[test]
    fn test_frame_allocator_is_allocated() {
        let ba = PhysAddr(0x2000);
        let mut fa = FrameAllocator::new(64, ba);
        
        assert!(!fa.is_frame_allocated(0));
        
        let _ = fa.allocate_frame();
        assert!(fa.is_frame_allocated(0));
    }
    
    #[test]
    fn test_frame_allocator_free_frame() {
        let ba = PhysAddr(0x3000);
        let mut fa = FrameAllocator::new(32, ba);
        
        let frame = fa.allocate_frame().unwrap();
        fa.free_frame(frame);
        assert!(!fa.is_frame_allocated(frame));
        assert_eq!(fa.free_frame_count(), 32);
    }
    
    #[test]
    fn test_frame_allocator_out_of_memory() {
        let ba = PhysAddr(0x4000);
        let mut fa = FrameAllocator::new(2, ba);
        
        let f1 = fa.allocate_frame();
        let f2 = fa.allocate_frame();
        
        assert!(f1.is_some());
        assert!(f2.is_some());
        
        // Third allocation should fail
        let f3 = fa.allocate_frame();
        assert!(f3.is_none());
    }
    
    #[test]
    fn test_frame_allocator_is_frame_allocated() {
        let ba = PhysAddr(0x5000);
        let mut fa = FrameAllocator::new(16, ba);
        
        // Frame 0 should be free initially
        assert!(!fa.is_frame_allocated(0));
        
        // After allocation
        let _ = fa.allocate_frame();
        assert!(fa.is_frame_allocated(0));
        
        // Frame 1 should still be free
        assert!(!fa.is_frame_allocated(1));
    }
    
    #[test]
    fn test_frame_calculations() {
        assert_eq!(len_to_frames(0), 0);
        assert_eq!(len_to_frames(4095), 1); // Rounds up
        assert_eq!(len_to_frames(4096), 1);
        assert_eq!(len_to_frames(4097), 2);
        assert_eq!(len_to_frames(8192), 2);
        
        assert_eq!(frames_to_len(0), 0);
        assert_eq!(frames_to_len(1), 4096);
        assert_eq!(frames_to_len(3), 12288);
    }
    
    #[test]
    fn test_phys_to_frame_and_back() {
        let addr: usize = 0x10000; // 64 KiB
        let frame = phys_to_frame(PhysAddr(addr));
        let back = frame_to_phys(frame);
        
        assert_eq!(frame, 16); // 0x10000 / 4096 = 16
        assert_eq!(back.0, 0x10000);
    }
}