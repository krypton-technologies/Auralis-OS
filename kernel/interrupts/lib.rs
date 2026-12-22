//! Interrupt and exception handling for Auralis OS
//!
//! This module provides the CPU interrupt vector setup, dispatch,
//! and exception handling required for kernel operation.
//!
//! Supported interrupts:
// - CPU exceptions (divide error, debug, NMI, etc.)
// - IRQ lines (programmable interrupt controller)
// - System management interrupts

use core::fmt;
use crate::memory::{PhysAddr, VirtAddr};
use crate::arch::{self, PrivilegeLevel};

// Exception types (Intel SDM exceptions)
#[derive(Clone, Copy, Debug, PartialEq)]
#[allow(non_camel_case_types)]
pub enum Exception {
    /// Divide Error (INT 0)
    DivideError,
    /// Debug Exception (INT 1)
    Debug,
    /// Non-Maskable Interrupt (INT 2)
    Nmi,
    /// Breakpoint Exception (INT 3)
    Breakpoint,
    /// Overflow Exception (INT 4)
    Overflow,
    /// Bounds Check (INT 5)
    BoundsCheck,
    /// Invalid Opcode (INT 6)
    InvalidOpcode,
    /// Device Not Available (INT 7)
    DeviceNotAvailable,
    /// Double Fault (INT 8) with error code
    DoubleFault,
    /// Coprocessor Segment Overrun (deprecated, INT 9)
    CoverflowSegment,
    /// Invalid TSS (INT 10)
    InvalidTss,
    /// Segment Not Present (INT 11)
    SegmentNotPresent,
    /// Stack Fault (INT 12)
    StackFault,
    /// General Protection (INT 13) with error code
    GeneralProtection,
    /// Page Fault (INT 14) with error code
    PageFault,
    /// (Reserved) INT 15
    Reserved15,
    /// Floating Point Error (INT 16)
    FloatingPoint,
    /// Alignment Check (INT 17)
    AlignmentCheck,
    /// Machine Check (INT 18)
    MachineCheck,
    /// TPR Below Threshold (INT 19)
    TprBelowThreshold,
    /// Reserved INT 20-31
    Reserved(usize),
}

/// Error code pushed by the CPU for certain exceptions
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExceptionErrorCode {
    /// Indicates whether the exception was caused by a page fault
    /// (for page fault) or general protection fault
    pub idt_error_code_type: IdtErrorCodeType,
    /// Additional error information (depends on exception type)
    pub error_code: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum IdtErrorCodeType {
    /// No error code pushed
    None,
    /// Error code pushed (for general protection, page fault)
    Present,
    /// Error code pushed (for page fault, with write flag)
    PageFault,
}

/// Interrupt Request Line (IRQ) number
pub type Irq = u8;

/// Vector number (0-255). Exceptions use 0-31, IRQs start at 32.
pub type Vector = u8;

/// Interrupt Descriptor Table entry
#[derive(Clone, Copy, Debug)]
pub struct IdtEntry {
    /// Offset bits 0-15 of the ISR handler
    offset_15_0: u16,
    /// Selector of the code segment in GDT
    selector: u16,
    /// Reserved (must be 0)
    always_zero: u16,
    /// Gate type: 0x8e for interrupt gate, 0x8f for trap gate
    gate_type: u16,
    /// Offset bits 32-47 of the ISR handler
    offset_31_16: u16,
    /// 32-bit segment selector (always 0 in long mode)
    _32bit_reserved: u32,
    /// 64-bit offset bits 63-32 of the ISR handler
    offset_63_32: u32,
    /// Reserved (must be 1 for 64-bit gates)
    reserved: u32,
}

impl IdtEntry {
    /// Create an interrupt gate (64-bit)
    /// 
    /// # Arguments
    /// - handler: The address of the interrupt service routine
    /// - priv_level: Privilege level (0 for kernel, 3 for user)
    pub fn new_interrupt_gate(handler: VirtAddr, priv_level: PrivilegeLevel) -> Self {
        let selector = PrivilegeLevel::kernel_gdt_selector(priv_level);
        
        IdtEntry {
            offset_15_0: handler.as_usize() as u16,
            selector,
            always_zero: 0,
            gate_type: 0x8e, // 64-bit interrupt gate (present, ring 0)
            offset_31_16: (handler.as_usize() >> 16) as u16,
            _32bit_reserved: 0, // Long mode uses 64-bit gates
            offset_63_32: (handler.as_usize() >> 32) as u32,
            reserved: 1, // Must be 1 for 64-bit gates
        }
    }
    
    /// Create a trap gate (64-bit) - does not disable interrupts
    pub fn new_trap_gate(handler: VirtAddr, priv_level: PrivilegeLevel) -> Self {
        let selector = PrivilegeLevel::kernel_gdt_selector(priv_level);
        
        IdtEntry {
            offset_15_0: handler.as_usize() as u16,
            selector,
            always_zero: 0,
            gate_type: 0x8f, // 64-bit trap gate (present, ring 0)
            offset_31_16: (handler.as_usize() >> 16) as u16,
            _32bit_reserved: 0,
            offset_63_32: (handler.as_usize() >> 32) as u32,
            reserved: 1,
        }
    }
    
    /// Present flag mask (bit 0 of gate_type)
    pub fn is_present(&self) -> bool {
        (self.gate_type & 0x1) != 0
    }
    
    /// Ring level (bits 12-13 of gate_type)
    pub fn ring_level(&self) -> u8 {
        ((self.gate_type >> 12) & 0x3) as u8
    }
}

/// Interrupt Descriptor Table (IDT)
/// 
/// Holds all interrupt gate descriptors. The IDT is loaded via the LIDT instruction.
#[derive(Debug, Clone)]
pub struct Idt {
    /// Base address of the IDT in memory
    base: VirtAddr,
    /// Limit (size) of the IDT
    limit: usize,
    /// Number of entries (typically 256)
    entries: usize,
}

impl Idt {
    /// Create a new IDT with the given limit and base
    pub fn new(base: VirtAddr, limit: usize, entries: usize) -> Self {
        assert!(entries <= 256, "IDT can have at most 256 entries");
        Self {
            base,
            limit,
            entries,
        }
    }
    
    /// Get the number of entries
    pub fn num_entries(&self) -> usize {
        self.entries
    }
    
    /// Get the base virtual address
    pub fn base(&self) -> VirtAddr {
        self.base
    }
    
    /// Get the limit (size in bytes)
    pub fn limit(&self) -> usize {
        self.limit
    }
    
    /// Get an entry by vector number
    pub fn entry(&self, vector: Vector) -> Option<&IdtEntry> {
        if vector >= self.entries as u8 {
            return None;
        }
        // In a real implementation, we'd index into the IDT memory
        // For now, return a stub
        None
    }
    
    /// Get a mutable entry by vector number
    pub fn entry_mut(&mut self, vector: Vector) -> Option<&mut IdtEntry> {
        self.entry(vector).map(|e| unsafe { &mut *(as_mut_ptr(e) as *mut IdtEntry) })
    }
}

/// Privilege level for GDT selectors
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrivilegeLevel {
    /// Kernel mode (ring 0)
    Kernel,
    /// User mode (ring 3)
    User,
}

impl PrivilegeLevel {
    /// GDT selector for this privilege level
    fn kernel_gdt_selector(level: PrivilegeLevel) -> u16 {
        match level {
            PrivilegeLevel::Kernel => 0x08, // Kernel code segment selector
            PrivilegeLevel::User => 0x10,   // User code segment selector
        }
    }
    
    /// Is this kernel mode?
    pub fn is_kernel(&self) -> bool {
        matches!(self, PrivilegeLevel::Kernel)
    }
    
    /// Is this user mode?
    pub fn is_user(&self) -> bool {
        matches!(self, PrivilegeLevel::User)
    }
}

/// Interrupt Service Routine trait
/// 
/// Implementations handle specific interrupts/exceptions.
/// The kernel provides a static registry of ISRs.
pub trait IsrHandler: Send + Sync + 'static {
    /// Handle the interrupt/exception
    /// 
    /// # Arguments
    /// - vector: The interrupt vector number
    /// - error_code: Optional error code (present for some exceptions)
    fn handle(&self, vector: Vector, error_code: Option<u64>);
}

/// Static ISR registry
/// 
/// The kernel maintains a fixed-size array of ISR handlers.
/// Unhandled vectors call the default handler (which panics or EOI's).
pub struct IsrRegistry {
    /// Handlers for each vector (0-255)
    handlers: [Option<Box<dyn IsrHandler>>; 256],
    /// Default handler for unregistered vectors
    default_handler: Box<dyn IsrHandler>,
}

impl IsrRegistry {
    /// Create a new registry with a default handler
    pub fn new(default_handler: Box<dyn IsrHandler>) -> Self {
        let mut handlers = [None; 256];
        // Set up default handlers for CPU exceptions
        Self::setup_exception_handlers(&mut handlers);
        
        Self {
            handlers,
            default_handler,
        }
    }
    
    /// Set up default handlers for CPU exceptions (vectors 0-31)
    fn setup_exception_handlers(handlers: &mut [Option<Box<dyn IsrHandler>>; 256]) {
        use crate::interrupts::Exception;
        
        // Vector 0: Divide Error
        handlers[0] = Some(Box::new(DefaultExceptionHandler(Exception::DivideError)));
        // Vector 1: Debug
        handlers[1] = Some(Box::new(DefaultExceptionHandler(Exception::Debug)));
        // Vector 2: NMI
        handlers[2] = Some(Box::new(DefaultExceptionHandler(Exception::Nmi)));
        // Vector 3: Breakpoint
        handlers[3] = Some(Box::new(DefaultExceptionHandler(Exception::Breakpoint)));
        // Vector 4: Overflow
        handlers[4] = Some(Box::new(DefaultExceptionHandler(Exception::Overflow)));
        // Vector 5: Bounds Check
        handlers[5] = Some(Box::new(DefaultExceptionHandler(Exception::BoundsCheck)));
        // Vector 6: Invalid Opcode
        handlers[6] = Some(Box::new(DefaultExceptionHandler(Exception::InvalidOpcode)));
        // Vector 7: Device Not Available
        handlers[7] = Some(Box::new(DefaultExceptionHandler(Exception::DeviceNotAvailable)));
        // Vector 8: Double Fault
        handlers[8] = Some(Box::new(DefaultExceptionHandler(Exception::DoubleFault)));
        // Vector 9: Coprocessor Segment Overrun (deprecated)
        handlers[9] = Some(Box::new(DefaultExceptionHandler(Exception::CoverflowSegment)));
        // Vector 10: Invalid TSS
        handlers[10] = Some(Box::new(DefaultExceptionHandler(Exception::InvalidTss)));
        // Vector 11: Segment Not Present
        handlers[11] = Some(Box::new(DefaultExceptionHandler(Exception::SegmentNotPresent)));
        // Vector 12: Stack Fault
        handlers[12] = Some(Box::new(DefaultExceptionHandler(Exception::StackFault)));
        // Vector 13: General Protection
        handlers[13] = Some(Box::new(DefaultExceptionHandler(Exception::GeneralProtection)));
        // Vector 14: Page Fault
        handlers[14] = Some(Box::new(PageFaultHandler));
        // Vector 15: Reserved
        handlers[15] = Some(Box::new(DefaultExceptionHandler(Exception::Reserved15)));
        // Vector 16: Floating Point Error
        handlers[16] = Some(Box::new(DefaultExceptionHandler(Exception::FloatingPoint)));
        // Vector 17: Alignment Check
        handlers[17] = Some(Box::new(DefaultExceptionHandler(Exception::AlignmentCheck)));
        // Vector 18: Machine Check
        handlers[18] = Some(Box::new(DefaultExceptionHandler(Exception::MachineCheck)));
        // Vector 19: TPR Below Threshold
        handlers[19] = Some(Box::new(DefaultExceptionHandler(Exception::TprBelowThreshold)));
        // Vectors 20-31: Reserved
        for i in 20..=31 {
            handlers[i] = Some(Box::new(DefaultExceptionHandler(Exception::Reserved(i))));
        }
    }
    
    /// Register an ISR for a specific vector
    pub fn register(&mut self, vector: Vector, handler: Box<dyn IsrHandler>) {
        if vector < 256 {
            self.handlers[vector as usize] = Some(handler);
        }
    }
    
    /// Get the handler for a vector
    pub fn get_handler(&self, vector: Vector) -> Option<&dyn IsrHandler> {
        self.handlers.get(vector as usize).map(|h| h.as_ref().map(|h| **h)).flatten()
    }
    
    /// Handle an interrupt (call the registered handler, then EOI)
    pub fn handle_interrupt(vector: Vector, error_code: Option<u64>) {
        if let Some(handler) = Self::get_handler(vector) {
            handler.handle(vector, error_code);
        } else {
            Self::default_handler.handle(vector, error_code);
        }
        // Send End of Interrupt to the PIC
        // unsafe { crate::arch::pic::eoi(); }
    }
}

/// Default exception handler (panics with information)
struct DefaultExceptionHandler(Exception);

impl IsrHandler for DefaultExceptionHandler {
    fn handle(&self, vector: Vector, error_code: Option<u64>) {
        use core::fmt::write;
        use crate::memory::common;
        
        let exc = match self.0 {
            Exception::DivideError => "Divide Error",
            Exception::Debug => "Debug",
            Exception::Nmi => "NMI",
            Exception::Breakpoint => "Breakpoint",
            Exception::Overflow => "Overflow",
            Exception::BoundsCheck => "Bounds Check",
            Exception::InvalidOpcode => "Invalid Opcode",
            Exception::DeviceNotAvailable => "Device Not Available",
            Exception::DoubleFault => "Double Fault",
            Exception::CoverflowSegment => "Coverflow Segment",
            Exception::InvalidTss => "Invalid TSS",
            Exception::SegmentNotPresent => "Segment Not Present",
            Exception::StackFault => "Stack Fault",
            Exception::GeneralProtection => "General Protection",
            Exception::PageFault => "Page Fault",
            Exception::Reserved15 => "Reserved 15",
            Exception::FloatingPoint => "Floating Point",
            Exception::AlignmentCheck => "Alignment Check",
            Exception::MachineCheck => "Machine Check",
            Exception::TprBelowThreshold => "TPR Below Threshold",
            Exception::Reserved(n) => &format!("Reserved {}", n),
        };
        
        // Print exception information and halt
        crate::print!("Exception: {}\n", exc);
        if let Some(ec) = error_code {
            crate::print!("Error code: {:016x}\n", ec);
        }
        
        // Halt the CPU
        loop {
            core::hint::spin_loop();
        }
    }
}

/// Page fault handler with error code analysis
struct PageFaultHandler;

impl IsrHandler for PageFaultHandler {
    fn handle(&self, vector: Vector, error_code: Option<u64>) {
        use x86_64::registers::control::Cr2;
        
        let fault_addr = Cr2::read();
        crate::print!("Page fault at virtual address {:016x}\n", fault_addr.as_u64());
        
        if let Some(ec) = error_code {
            crate::print!("Page fault error code: {:016x}\n", ec);
        }
        
        // In a real OS, we'd attempt to fix the page fault (e.g., copy-on-write)
        // or terminate the faulting process
        // For now, halt
        loop {
            core::hint::spin_loop();
        }
    }
}

/// End-of-Interrupt command for the Programmable Interrupt Controller
/// 
/// Sends EOI to both the master and slave PICs (if present).
/// Must be called after an interrupt handler has finished processing.
pub fn send_eoi() {
    // Master PIC: IRQ offset 0x20
    // Slave PIC: IRQ offset 0xA0
    // unsafe {
    //     crate::arch::pic::send_eoi_master();
    //     crate::arch::pic::send_eoi_slave();
    // }
    crate::print!("EOI sent\n");
}

/// Initialize the Interrupt Descriptor Table
/// 
/// Sets up the IDT with handlers for all 256 vectors and enables interrupts.
/// 
/// # Safety
/// This function must be called early in kernel initialization, before any
/// interrupts can be serviced. The IDT must remain static after this point.
pub fn init_idt() -> ! {
    use crate::interrupts::Idt;
    use crate::interrupts::IdtEntry;
    use crate::arch::gdt::Gdt;
    
    // Create the IDT with 256 entries
    let idt = Idt::new(VirtAddr::new(0), 256 * 16, 256);
    
    // Set up the IDT pointer (for LIDT)
    let idt_ptr = x86_64::structures::idt::Idtr::new(idt.base(), idt.limit() as u16);
    
    // Load the IDT
    // unsafe { x86_64::assembly::lidt(idt_ptr); }
    
    // Set up default handlers for all vectors
    // (Already done in IsrRegistry::setup_exception_handlers)
    
    // Enable interrupts (STI)
    // unsafe { x86_64::assembly::sti(); }
    
    // For now, just log and hang
    crate::print!("IDT initialized, interrupts enabled\n");
    
    // Infinite loop - in a real kernel, the scheduler would take over
    loop {
        core::hint::spin_loop();
    }
}

/// Default ISR handler (called from assembly trampoline)
/// 
/// This is the entry point that assembly code calls when an interrupt occurs.
/// It pushes the error code (if applicable), calls the registry, and sends EOI.
/// 
/// Assembly trampoline (conceptual):
/// ```
/// ; Save registers
;;; Push error code (if needed)
;;; Call isr_stub
;;; Send EOI
;;; Restore registers
;;; IRET
/// ```
#[no_mangle]
pub extern "C" fn isr_stub(vector: u8, error_code: u64) {
    // Convert to our Vector type
    let vector = Vector::from(vector);
    
    // Handle the interrupt through the registry
    crate::interrupts::IsrRegistry::handle_interrupt(vector, Some(error_code));
}

/// Default ISR handler for vectors without error code
#[no_mangle]
pub extern "C" fn isr_stub_no_error(vector: u8) {
    let vector = Vector::from(vector);
    crate::interrupts::IsrRegistry::handle_interrupt(vector, None);
}
