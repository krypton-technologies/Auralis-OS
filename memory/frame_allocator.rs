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
    /// # Panics
    /// Panics if `frame >= self.total_frames`.
    pub fn free_frame(&mut self, frame: usize) {
        assert!(frame < self.total_frames, "Frame index out of bounds: {} >= {}", frame, self.total_frames);
        
        let idx = frame / 64;
        let offset = frame % 64;
        
        // Clear the bit (mark as free)
        self.bitmap[idx] &= !(1u64 << offset);
        
        if self.free_frames < self.total_frames {
            self.free_frames += 1;
        }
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
    /// - Kernel image memory and reserved regions will be marked as allocated.
    pub unsafe fn init_from_map(
        &mut self,
        memory_map: &[crate::memory::phys_mem::MemoryRegion],
        kernel_start: PhysAddr,
        kernel_end: PhysAddr,
    ) -> Result<(), AllocError> {
        // First pass: count available frames
        let mut available_frames = 0usize;
        let mut reserved_ranges: Vec<(usize, usize)> = Vec::new(); // (start_frame, end_frame)
        
        for region in memory_map {
            let start_frame = phys_to_frame(PhysAddr(region.base.0));
            let end_frame = phys_to_frame(PhysAddr(region.base.0 + region.length));
            
            match region.memory_type {
                crate::memory::phys_mem::MemoryType::Available => {
                    // Count available frames, but don't exceed total_frames limit
                    let region_frames = end_frame.saturating_sub(start_frame);
                    available_frames = available_frames.saturating_add(region_frames);
                }
                _ => {
                    // Reserved memory - mark as reserved
                    reserved_ranges.push((start_frame, end_frame));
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
        
        self.total_frames = available_frames.saturating_sub(kernel_frames).saturating_sub(allocator_overhead);
        self.free_frames = self.total_frames;
        
        // Second pass: mark reserved frames as allocated
        for (start_frame, end_frame) in &reserved_ranges {
            let start = start_frame.min(self.total_frames);
            let end = end_frame.min(self.total_frames);
            
            for frame in *start..*end {
                if let Some(f) = self.allocate_frame() {
                    // Frame already marked allocated
                } else {
                    // Out of bitmap space - this shouldn't happen if calculated correctly
                }
            }
        }
        
        // Mark kernel image frames as reserved
        if kernel_end.0 > kernel_start.0 {
            let ks = phys_to_frame(kernel_start);
            let ke = phys_to_frame(kernel_end);
            
            for frame in ks..ke {
                self.allocate_frame();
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
        return Err(AllocError::InvalidAddress);
    }
    
    frames.free_frame(frame);
    Ok(())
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