# Auralis Universal Runtime — Security Model

**Status date:** 2026-12-23
**Branch:** `feature/aur-elf-loader` (built on `feature/aur-universal-runtime`)

This document distinguishes the security properties **implemented in the
current detection/registry/ELF-loader-foundation code** from the **planned
strict-by-default sandbox**, which does not exist in code yet. The ELF64 loader
foundation hardens parsing, validation, mapping requests, and stack layout, but
has no real kernel backend and no privilege transition. Nothing in this
document should be read as claiming that untrusted applications can currently
be executed safely; they cannot be executed at all.

## 1. Security Principles

1. **Kernel independence.** AUR is userspace-only. The kernel stays `no_std`
   and was not modified for AUR. Future sandbox enforcement must be designed
   around whatever process/memory mediation primitives the kernel eventually
   provides; AUR does not assume or invent kernel syscalls that do not exist.
2. **Detection is not permission.** Identifying a file as PE, ELF, Mach-O, APK,
   or a package grants it no execution right. The runtime registry separately
   reports whether a sandboxed runtime is available (currently: none).
3. **Untrusted input.** Every executable, package, archive, or disk image is
   untrusted input. Detection parses hostile bytes and must fail closed:
   malformed inputs are rejected, never coerced into a detected format.
4. **Never trust extensions.** Format decisions use content only; a `.txt`
   name cannot hide executable bytes from detection, and an `.exe` name cannot
   make text executable.
5. **Strict-by-default / default-deny (planned execution).** Once execution
   infrastructure exists, no application runs without explicit per-application
   grants for each resource category and least-privilege limits.
6. **No false assurance.** Unavailable runtimes are reported as unavailable with
   a reason; security tests are not claimed unless executed.

## 2. Implemented Today (Detection, Registry, and ELF Loader Foundation Hardening)

### 2.1 Parser safety

`detect(bytes: &[u8])` is pure, performs no I/O, allocates nothing, spawns
nothing, and never executes input. Its current safety properties are:

- **Bounds-checked parsing only.** Slice access uses `get(..)`; offset and size
  arithmetic uses `checked_add`/`checked_mul`; invalid offsets yield
  `Malformed` rather than panics or wraparound.
- **Bounded work.**
  - PE: at most declared section count while validating each 40-byte section
    record; section table must lie in the input.
  - ELF: program-header and section-header tables must lie in the input and are
    iterated only within declared bounds.
  - Mach-O: load commands iterated within `sizeofcmds`; fat slices capped at
    `MAX_FAT_ARCHES = 32`.
  - ZIP: EOCD scan bounded to the trailing `22 + 65535` bytes; only the declared
    central-directory entry count is iterated.
  - RPM: index entries capped at 65,536 and header data length capped at
    256 MiB; both must also fit in the input.
  - `ar`/Debian: member sizes are decimal-parsed with a 10-digit limit and must
    fit in the input.
- **Fail-closed outcome classification.** Recognized signature + failed
  structure → `DetectionOutcome::Malformed(family, reason)`; unrecognized
  signature → `Unknown`. Malformed inputs are never reported as detected, and
  the registry tests prove no detected fixture can be planned for execution.
- **Ambiguity avoidance.** Java class files sharing `0xCAFEBABE` with fat Mach-O
  return `Unknown`; plain DOS `MZ` without `PE\0\0` returns `Unknown`; valid
  non-Debian `ar` archives return `Unknown`.
- **Explicit unsupported variants.** ZIP64 and multi-disk ZIP structures return
  `Malformed(Zip, UnsupportedVariant)` instead of mis-parsing sentinel values.

### 2.2 File wrapper limits

`detect_file(path)` (`std` feature only):

- reads metadata and rejects anything that is not a regular file;
- rejects files larger than `MAX_DETECTION_FILE_SIZE` (256 MiB) with an
  explicit `io::Error` instead of partial/streaming misclassification;
- only reads bytes and calls `detect`; never writes or executes.

Known limitation: metadata check and `std::fs::read` are not a single atomic
open/fstat sequence. Hostile concurrent filesystem mutation is not addressed
yet; this matters only once Auralis has a multi-user filesystem and should be
hardened (open, then `fstat` the handle, then read a bounded amount).

### 2.3 Registry honesty and execution refusal

- All seven built-in runtime candidates are
  `Unavailable(UnavailableReason::NotImplemented)`.
- `can_execute` / `available_for` / `plan_execution` require genuine
  availability and `Capability::SandboxedExecution`; no code in `auralis-ur`
  launches processes or calls a kernel loader. The ELF64 loader foundation only
  issues mapping requests through the caller-supplied `MemoryMapper` trait (mock
  only in tests) and an `ExecutionHandoff` trait (no real implementation).
- `ExecutionPlan` carries `sandbox_required: true` and
  `permissions_required: true`; planning still produces no execution today, and
  the built-in registry rejects every detected fixture.
- Availability is designed to come from a real probe in a future integration,
  not from a hard-coded flag or UI preference.

### 2.4 ELF64 loader foundation hardening (implemented and tested; mock mappings only)

`auralis-ur/src/elf/` treats ELF bytes as hostile input and enforces the
following properties before and during any mapping request:

- **Fail-closed ELF validation.** Only static x86_64 `ET_EXEC` ELF64 little-
  endian executables are accepted. Malformed/unsupported inputs fail with
  specific `ElfError` values and are never partially mapped. Checked arithmetic
  and bounds-checked slices cover header/table offsets, entry sizes, segment
  file ranges, virtual address plus memory size, and page rounding.
- **Bounded resource use.** Parsing/validation/planning is allocation-free and
  capped at 128 program headers, 32 `PT_LOAD` segments, 1 GiB `p_align`, a
  default 512 MiB mapped-image limit, and a fixed 33-region metadata table.
  Segments must map inside the canonical lower user half and above a null guard
  page (`0x1000`).
- **W^X enforcement.** `PT_LOAD` segments requesting write+execute are rejected;
  executable `PT_GNU_STACK` is rejected. The `MemoryMapper` contract forbids
  writable+executable mappings, and tests assert every `Map`/`Protect` operation
  uses safe permissions. For each segment the loader first maps the page range
  read/write and non-executable, zeroes it, copies the bounded file slice, zeroes
  BSS, and only then applies final permissions with `protect`. **File bytes are
  never mapped directly into executable memory.**
- **Overlap, alignment, and entry checks.** Page-overlapping `PT_LOAD` mappings,
  segments overlapping the stack reservation, misaligned/non-congruent
  `p_vaddr`/`p_offset`, invalid `p_align`, and entry points that are zero or
  outside the file-backed portion of an executable segment (including BSS) are
  rejected.
- **Unsupported features refused.** `ET_DYN`/`ET_REL`, `PT_INTERP`,
  `PT_DYNAMIC`, `PT_TLS`, non-x86_64 machines, unsupported class/endianness/
  OSABI, extended numbering, and invalid optional section-header metadata are
  rejected rather than ignored.
- **Cleanup on failure.** Mapping, zeroing, copying, permission changes, and
  stack setup are failure-checked; partial mappings are unmapped in reverse
  order best-effort. `MappedElf::release` consumes mapping metadata so stale
  metadata cannot be reused; duplicate stack setup is refused. Mock failure tests
  cover map/zero/protect and invalid stack-input paths.
- **Stack-layout validation.** The stack is mapped read/write, non-executable,
  with an unmapped guard page. Side-effecting non-executable stack is refused.
  Args/env reject interior NUL bytes and malformed env entries (`KEY=VALUE` with
  non-empty key required); stack size arithmetic is checked and overflows are
  rejected. `%rsp` is 16-byte aligned. `AT_RANDOM` is intentionally omitted
  because no kernel entropy source exists; the loader does not fabricate random
  bytes.

**Important boundary:** these guarantees are enforced only by the loader code
and by whatever implements `MemoryMapper`/`ExecutionHandoff`. The repository
contains only mock implementations used by tests. There is no kernel-backed
address space, page-table enforcement, ring-3 transition, syscall mediation, or
sandbox around the loader. `linux-elf-native` remains
`Unavailable(NotImplemented)`.

### 2.5 What is *not* protected yet

There is **no** sandbox, syscall filter, permission database, path mediation,
network isolation, resource limiter, audit log, or crash-isolation mechanism in
the repository. No real `MemoryMapper`/`ExecutionHandoff` backend, kernel user-
mode isolation, process address-space isolation, ASLR, `AT_RANDOM`, demand
paging, or syscall/exit path exists. A malicious caller-supplied mapper could
violate the documented `MemoryMapper` contract; kernel/hardware enforcement is
future work. Dynamic linking/shared libraries and TLS are unsupported and
rejected. No application can be executed by AUR, so the sandbox protections are
not merely bypassable — they are absent. Section 3 is design only.

## 3. Planned Sandbox Model (NOT IMPLEMENTED)

The following is the required design for future execution infrastructure. It
must be implemented and tested before any runtime is marked `Available`.

### 3.1 Permission categories

Per-application profiles are default-deny in every category:

| Category | Planned controls | Default |
|----------|------------------|---------|
| Filesystem | Explicit path grants (read-only or read/write), virtualized app root, path normalization/symlink resolution, no implicit access to home/system directories | Deny all |
| Network | Disabled by default; when granted, optional destination/host/CIDR/protocol/port allow-lists and explicit deny-lists | Deny all outbound/inbound |
| Process | Allow/deny child process creation, maximum children/processes, no host process inspection or signals | Deny spawning/inspection |
| Memory | Per-application heap/stack/total memory ceilings; reject mappings/allocations beyond limits; guard pages | Bounded default |
| CPU | Time budget/fair scheduling, priority limits, core affinity restrictions | Bounded default; no real-time priority |

Device/hardware access is not granted to compatibility runtimes by default and
requires an explicit future category. Windows-specific features (registry,
services, MSI installers) and macOS-specific services must not become an
implicit backdoor around these categories.

### 3.2 Enforcement architecture (planned)

```
launcher / desktop
    -> AUR Core: detect_file() -> DetectionResult
    -> RuntimeRegistry: plan_execution() -> ExecutionPlan (only if Available)
    -> Permission manager: explicit profile for application identity/version
    -> Sandbox broker: launches runtime with profile, mediates access,
       enforces limits, records audit events
    -> Runtime backend (separate process; modular; replaceable)
    -> Kernel primitives (future): process, memory, filesystem, time, IPC
    -> Termination status / violations reported to desktop
```

Planned properties:

- **Complete mediation:** every resource operation by a sandboxed runtime goes
  through the broker/enforced kernel boundary; runtimes do not get direct
  ambient authority.
- **Explicit launch-time grants:** users see requested categories
  (filesystem, network, process, memory, CPU) for the detected application and
  approve/deny them; grants persist per application identity and are revocable.
- **Revocation:** removing a permission updates enforcement and terminates the
  application if a critical grant is revoked.
- **Crash isolation:** a crashing application or runtime terminates only its
  sandboxed instance and is reported to the desktop; host continues.
- **Audit logging:** permission checks, denials, violations, and lifecycle
  events are logged without recording sensitive file contents by default.
- **Least privilege for runtimes:** a runtime backend receives only the
  permissions granted to the application plus the runtime's documented minimum
  needs (for example read-only access to its own runtime installation).
- **No "unbreakable" claims:** security properties must be tied to concrete
  tests and threat-model boundaries.

### 3.3 Application lifecycle flow (planned)

1. User opens a file; desktop calls `detect_file`.
2. If `Unknown`/`Malformed`, show inspection/error details; no execution path.
3. If detected, query registry. If no runtime is available, explain exactly
   why (for example "PE32+ x86_64 detected; no available runtime supports
   this format yet") and do not offer a fake Run action.
4. If an available sandboxed runtime exists (future), show detected metadata,
   requested permissions, and runtime identity; user grants/denies each
   category.
5. Sandbox broker starts runtime under the profile; output/crash is reported;
   permissions can be revoked; audit events are recorded.

## 4. Threat Model

| Threat | Vector | Current mitigation (now) | Required future mitigation |
|--------|--------|--------------------------|----------------------------|
| Malicious executable | User opens untrusted binary | No execution path; detection and static loader planning only; registry always unavailable | Sandbox + explicit permissions + runtime isolation |
| Parser exploit (memory corruption/DoS) | Crafted PE/ELF/Mach-O/ZIP/etc. | Memory-safe Rust, bounded loops, checked arithmetic, size caps, malformed rejection tests | Fuzzing, streaming limits, ongoing parser hardening |
| Malicious ELF headers/segments | Crafted ELF64 offsets, sizes, alignment, overlaps, entry, flags | Checked arithmetic, fixed caps, W^X/stack/entry/overlap/alignment rejection, `ElfError` tests | Fuzz loader parsing/validation; keep fail-closed defaults |
| File bytes directly executable | Loader maps file content executable | Two-phase map RW+NX → zero/write/BSS → `protect`; W+X refused in validation and mapper contract; tests assert safe permissions for every map/protect | Kernel/hardware page-permission enforcement in real backend |
| Partial mapping leak on failure | Mapper/stack operation fails midway | Reverse-order best-effort cleanup on every error path; `MappedElf::release` consumes metadata; mock failure tests | Real backend error-injection tests once mapper exists |
| Stack/argument injection or overflow | Args/env with NUL, malformed env, oversized layout | NUL/env-format validation, checked layout arithmetic, bounded stack, guard page; no `AT_RANDOM` fabricated | Kernel entropy for `AT_RANDOM`, real stack growth/guard enforcement |
| Extension spoofing | `.exe`/`.txt` mismatch | Extension ignored; spoofing fixtures tested | Preserve content-based detection in UI and MIME handling |
| Unsupported variant confusion | ZIP64, multi-disk, Java `CAFEBABE`, DOS MZ, dynamic ELF | Explicit `UnsupportedVariant`/`Unknown`/loader rejection outcomes, tested | Keep fail-closed defaults as formats evolve |
| Filesystem data leakage | Runtime reads host files | No runtime executes; loader takes caller-provided bytes only | Filesystem isolation + path mediation + default-deny |
| Network abuse | Runtime makes connections | No runtime executes | Network default-deny + destination policy |
| Resource exhaustion | Runtime consumes memory/CPU/processes | Detection/loader parsing bounded; no runtime executes | Memory/CPU/process quotas + monitoring |
| Host crash by guest | Guest fault/syscall | No runtime executes; no ring-3 handoff backend | Process/memory isolation + crash containment |
| Runtime supply-chain / license issue | Bundling third-party runtime code | None bundled/linked; no third-party crates in `auralis-ur` | Audit + license compliance before integration |

## 5. Third-Party Runtime Security Considerations

Details are in `docs/AUR_THIRD_PARTY_AUDIT.md`. Key points for the security
model:

- Compatibility runtimes (Wine, QEMU user-mode, Box64, FEX, ART, Darling) are
  large, security-sensitive codebases that process attacker-controlled binaries
  and implement large syscall/API surfaces. They must run as sandboxed separate
  processes, never inside AUR Core and never in the kernel.
- Several depend on Linux-like host kernel interfaces (signals, `mmap`, futex,
  dynamic loading, or syscall emulation). Auralis cannot assume these exist;
  adapting them would require a deliberate, security-reviewed host interface
  layer, not ad-hoc kernel additions.
- Permissive licenses (MIT for Box64/FEX, Apache-2.0 for ART) and copyleft
  licenses (LGPL-2.1-or-later for Wine, GPL-2.0 for QEMU, GPL-3.0 for Darling)
  each impose distribution obligations. License compliance is separate from,
  and not a substitute for, sandboxing.

## 6. Security Test Status

Executed and passed (2026-12-23, see `docs/AUR_COMPATIBILITY_MATRIX.md`):

- 11 malformed fixture cases rejected with exact `FormatFamily` and
  `MalformedReason` (`malformed_fixtures_are_safely_rejected`).
- Unit tests for truncated/empty/invalid inputs across PE, ELF, Mach-O, ZIP,
  ar, RPM, CFB, XAR, DMG, plus Java-class and DOS-MZ ambiguity.
- Extension spoofing test (`file_extension_is_ignored`).
- `detect_file` rejects directories and reports missing files explicitly.
- Registry tests prove all built-in runtimes are unavailable and no detected
  fixture can be planned for execution, including files whose kind is
  `Executable`.
- 19 ELF64 loader integration tests passed (2026-12-23): malformed/truncated/
  overflow/alignment/overlap/entry/architecture/type/dynamic/TLS/executable-
  stack rejection; W+X and permissions contract; no file→executable map;
  BSS/padding zeroing; bounded stack/args/env/auxv layout; duplicate stack
  setup rejection; cleanup on mock map/zero/protect failures; real fixture
  parse/validate/plan/mock-map/mock-handoff/release. No test entered user mode
  or executed an ELF.

Planned tests that are **not** implemented or claimed: fuzzing/corpus testing,
real kernel-backed mapper/handoff failure tests, user-mode isolation tests,
sandbox enforcement tests (filesystem/network/process/memory/CPU), permission
prompt/revocation tests, crash-isolation tests, and cross-application isolation
tests. They cannot pass or fail until kernel execution infrastructure exists.

---

*Security model version: 0.3 (adds ELF64 loader hardening vs kernel blockers)*
*Last updated: 2026-12-23*
