# Auralis Universal Runtime (AUR) — Architecture Documentation

## 1. Overview

Auralis Universal Runtime (AUR) is a userspace application compatibility subsystem for Auralis OS. Its purpose is to detect, identify, and potentially execute applications designed for other operating systems (Windows, macOS, Android, Linux).

**Key design principles**:
- AUR operates entirely in userspace; the kernel remains independent and minimal (`no_std`).
- Detection and execution are separate capabilities; detection never implies execution.
- Security is strict-by-default; no application executes with unrestricted system access.
- All runtimes are independent and replaceable; no runtime is permanently bundled.
- The kernel provides only essential syscalls; AUR does not modify kernel interfaces.

## 2. High-Level Architecture

```
+----------------------+       +--------------------------+
|  Auralis Userspace   |       |   AUR Core Subsystem     |
+----------------------+       +--------------------------+
|  Application Launcher|<----->|  Format Detection        |
|  Desktop Integration |<----->|  Runtime Registry        |
|  Package Manager     |<----->|  Compatibility Database  |
+-----------+-----------+ +--------------------------+
            |                   |
            v                   v
+----------------------+   +----------------------+
|  Format Handlers     |   |  Execution Engine    |
|  (Windows PE,       |   |  (process management, |
|   macOS Mach-O,     |   |   memory isolation,  |
|   Android APK,      |   |   crash isolation)   |
|   Linux ELF)        |   +----------------------+
+-----------+-----------+
            |
            v
+----------------------+
|  Kernel Interface    |
|  (minimal syscalls)  |
+----------------------+
```

## 3. Component Details

### 3.1 AUR Core

The core subsystem provides:

- **Application detection**: Identify file formats using magic bytes and structural validation
- **Runtime registry**: Track available compatibility runtimes and their capabilities
- **Compatibility database**: Store format-run mapping and status information
- **Error reporting**: Describe why an application cannot be executed

### 3.2 Format Handlers

Each format handler is an independent module responsible for:

- **Detection**: Given a byte sequence, determine if it matches the format
- **Metadata extraction**: Extract basic application information (architecture, entry point)
- **Execution preparation**: Prepare execution environment (if runtime available)

**Supported formats (roadmap)**:

| Ecosystem | Format | Handler Status |
|-----------|--------|----------------|
| Windows | PE (.exe, .dll) | Planned |
| macOS | Mach-O, DMG | Planned |
| Android | APK, APKS, XAPK | Planned |
| Linux | ELF, AppImage, deb, rpm | Early milestone |

### 3.3 Execution Infrastructure

When a runtime is available, the execution infrastructure provides:

- **Process management**: Create and manage application processes
- **Filesystem isolation**: Per-application filesystem permissions
- **Permission management**: Network, file system, and device access
- **Resource limits**: Memory and CPU limits per application
- **Crash isolation**: Prevent application crashes from affecting the host
- **Logging**: Application and runtime logging

### 3.4 Kernel Interface

The kernel provides minimal syscalls that AUR may use:

- **Process creation**: Create child processes
- **Memory mapping**: Map/Unmap memory regions
- **File I/O**: Open/Read/Write/Close files
- **Time services**: Get system time
- **Interrupt handling**: Acknowledge and end interrupts

**The kernel does NOT provide**:
- Windows API translation
- POSIX compatibility
- Graphics drivers
- Network stack
- Device drivers

These must be provided or omitted by runtimes.

## 4. Detection Logic

### 4.1 Magic Byte Detection

Each format has a set of magic bytes (byte sequence patterns) at fixed offsets that identify the format:

| Format | Magic Bytes (offset) | Description |
|--------|---------------------|-------------|
| PE32+ executable | `4D 5A` (0x00) | "MZ" signature, followed by "PE\0\0" at offset 0x3C |
| PE32 executable | `5A 4D` (0x00) | "MZ" signature (same format, 32-bit) |
| Mach-O 64-bit | `7F 45 4C 46 02 00` (0x00) | ELF header with Mach-O magic |
| ELF 64-bit | `7F 45 4C 46` (0x00) | `\x7fELF` standard ELF header |
| APK (ZIP) | `50 4B 03 04` (0x00) | ZIP signature |
| ELF 32-bit | `7F 45 4C 46 01 00 00 00` (0x00) | ELF header with 32-bit flag |

### 4.2 Detection Algorithm

```
detect_format(bytes: &[u8]) -> Option<FormatId>:
    1. Check PE signatures (MZ at offset 0, PE\0\0 at offset 0x3C)
    2. Check ELF magic (\x7fELF at offset 0)
    3. Check Mach-O magic (within ELF or standalone)
    4. Check ZIP signature (APK detection)
    5. Return None if no format matches
```

### 4.2 Metadata Extraction

After detection, extract basic metadata:

- **Architecture**: x86_64, aarch64, etc.
- **Entry point**: If identifiable from format headers
- **Library dependencies**: If listed in format headers
- **Malformed detection**: Reject files that pass magic bytes but have structural invalidity

## 5. Runtime Registry

### 5.1 Runtime Identification

Each runtime is identified by a unique ID and has:

- **Name**: Human-readable runtime name
- **Supported formats**: List of format IDs it can handle
- **Architecture compatibility**: Supported CPU architectures
- **Availability**: Whether the runtime is installed/configured
- **Capabilities**: What the runtime can do (execute, inspect only, etc.)

### 5.2 Runtime Registry API

```
register_runtime(id: RuntimeId, name: &str, formats: &[FormatId], architectures: &[Architecture], available: bool) -> bool

get_runtime(id: &RuntimeId) -> Option<RuntimeInfo>

list_runancies() -> Vec<RuntimeInfo>

get_capability(runtime_id: &RuntimeId, format_id: &FormatId) -> Capability
```

### 5.3 Capability Levels

| Capability | Description |
|-----------|-------------|
| DetectOnly | Can detect format, cannot execute |
| Execute (sandboxed) | Can execute in sandbox with permissions |
| Execute (full) | Can execute with minimal restrictions |
| NotAvailable | Runtime not installed/configured |

## 6. Security Model

### 6.1 Sandboxing Philosophy

- **Default-deny**: No application executes unless explicitly allowed.
- **Per-application permissions**: Each runtime declares what resources it needs.
- **Network permissions**: Explicit allow/deny per application.
- **Filesystem isolation**: Applications only access explicitly permitted paths.
- **Process isolation**: Each application runs in its own address space.
- **Memory limits**: Configurable per-application memory caps.
- **Crash isolation**: Application crashes do not terminate the host.

### 6.2 Permission Model

```
application -> requests -> runtime -> grants/rejects -> kernel
```

**Permission categories**:

| Category | Description |
|----------|-------------|
| filesystem | Read/write/execute specific paths |
| network | Outbound connections, specific destinations |
| system | Access to hardware, MSR registers, etc. |
| process | Ability to create child processes |
| memory | Maximum heap/stak size |

### 6.3 Access Path

```
downloaded package
    |
    v (scan with detection)
    |
  +-----+-----+
  |  AUR Core   |
  +-----+-----+
         |
     detect_format()
         |
     +-----v-----+
     | Format ID |
     +-----+-----+
         |
     +-----v-----+
     | Runtime   |
     +-----+-----+
         |
   grant?  no -> error
     |           |
     yes       |
     v           v
  +-----v-----+  +--------------+
  | Execute   |  | Report unsupported|
  | (sandboxed)|  +--------------+
  +-----+-----+
         |
         v
   terminated / crashed
```

## 7. Dependencies

AUR aims to minimize dependencies. Required external dependencies (if any):

- **magicbytes** crate or equivalent for format detection
- **elf** crate for ELF parsing (optional, only if needed for metadata)
- **zip** crate for APK detection (optional)

**No runtime dependencies** are bundled; AUR is designed to work with `no_std` where possible.

## 8. Integration with Auralis Desktop

### 7.1 Application Launching

- **Double-click**: Triggers AUR format detection -> runtime selection -> execution
- **Menu entry**: "Open with AUR" appears for unidentified files
- **Runtime selection dialog**: When multiple runtimes support a format

### 7.2 Application Metadata

- **Icon**: Extracted from format if available
- **Name**: Derived from package metadata or filename
- **Compatibility status**: "Supported", "Unsupported", "Experimental"
- **Error messages**: Clear explanations for unsupported applications

### 7.3 Workflow

```
user double-clicks file
    |
    v
  AUR detects format
    |
    v
  Runtime registry shows available runtimes
    |
    v
  User selects runtime (or auto-select)
    |
    v
  Permission dialog (if required)
    |
    v
  Execution in sandbox
    |
    v
  Result reported (success / error / unsupported)
```

## 9. Roadmap

| Milestone | Target | Status |
|-----------|--------|--------|
| A — Detection foundation | Magic byte detection, format identification | Planned |
| B — Runtime registry | Runtime tracking, capability reporting | Planned |
| C — Linux ELF detection | ELF magic detection, basic metadata | Phase 1 |
| D — Windows PE detection | PE magic detection, basic metadata | Phase 2 |
| E — macOS Mach-O detection | Mach-O magic detection | Phase 3 |
| F — Android APK detection | APK/ZIP magic detection | Phase 4 |
| G — Execution sandbox | Basic sandboxed execution (Linux ELF) | Future |
| H — Windows compatibility | Wine-based or similar | Future |
| I — macOS support | Disk-image inspection | Future |
| J — Android support | ART-like execution | Future |

---

*Architecture documentation version: 0.1*
*Last updated: 2026-12-23*