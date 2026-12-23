# AUR Desktop Integration (Design)

**Status date:** 2026-12-23
**Status:** DESIGN ONLY — no desktop UI or integration code exists yet.
**Branch:** `feature/aur-universal-runtime`

The desktop, launcher, file manager, and settings directories currently contain
only placeholder `mod.rs` files (`desktop/launcher`, `desktop/settings`,
`file-manager/rustyfiles-fork`, `userspace/*`). This document defines how those
components **should** consume the implemented `auralis-ur` API without
overstating what AUR can do. It introduces no invented runtime capability.

## 1. Integration Principles

1. **Show detection facts, not execution promises.** A detected format is
   displayed as identification plus metadata. "Run" is offered only when
   `RuntimeRegistry::plan_execution` succeeds with a genuinely available
   runtime; with today's built-in registry it never succeeds.
2. **Content-based handling.** The desktop must call `detect_file` (or
   `detect` on bytes) instead of choosing behavior from the file extension.
   Icons/MIME associations may still use extensions for cosmetics, but the
   action shown to the user must come from detection + registry.
3. **Explain unavailability.** Every negative outcome maps to a specific,
   human-readable reason rather than a generic failure:
   - `Unknown` → unrecognized content;
   - `Malformed { family, reason }` → recognized signature, invalid structure
     (show family and sanitized reason);
   - `ArchitectureUnknown` → container/format does not expose a CPU
     architecture, so no runtime can be selected yet;
   - `NoRuntimeAvailable { format, architecture }` → detected successfully but
     no installed, available sandboxed runtime supports it;
   - I/O errors from `detect_file` → file missing, not regular (bundle/directory
     support is not implemented yet), or exceeds the 256 MiB limit.
4. **No installation or execution until the backend exists.** No "Install",
   "Run", or "Open" button should be wired to a no-op or false success. A
   disabled/absent action with an explanation is the correct current state.
5. **Modular runtime presentation.** Runtime names/status come from registry
   entries (ids `linux-elf-native`, `wine`, `box64`, `fex`, `qemu-user`,
   `android-art`, `darling`), not hard-coded marketing claims.
6. **Security UX is default-deny (future).** Any future permission dialog must
   request explicit grants per category and show denials/revocations clearly.

## 2. Current Integration Contract (`auralis-ur` API)

The desktop will consume the crate's public API once a Rust desktop harness is
wired to it:

| Desktop need | API |
|--------------|-----|
| Identify a file from content | `auralis_ur::detect_file(&Path) -> io::Result<DetectionOutcome>` |
| Identify in-memory bytes | `auralis_ur::detect(&[u8]) -> DetectionOutcome` |
| Show format/ecosystem/architecture/kind | `DetectionResult` fields (`format`, `architecture`, `machine_raw`, `entry_point`, `kind`, `container_entries`) |
| Show registry status | `RuntimeRegistry::with_builtin_candidates().entries()` |
| Check execution possibility | `registry.plan_execution(&result)` |
| List why a runtime is unavailable | `Availability::Unavailable(UnavailableReason)` and `UnavailableReason::as_str()` |

Constraints the UI must respect:

- `detect_file` refuses non-regular files (for example a future `.app` bundle
  directory) and files over 256 MiB. The UI should show the returned error
  rather than working around the limit or silently reading partial data.
- `DetectionResult` does not contain package names, versions, icons, or
  signatures. The UI must not fabricate those fields.
- `format.ecosystem()` and `format.as_str()` provide stable labels for
  grouping/display.

## 3. User Flows

### 3.1 Opening a file from the file manager / launcher

```
User activates a file
  -> AUR detection (detect_file)
      |-- I/O error ---------------------> Show error toast/dialog (e.g. too large, not a regular file)
      |-- Unknown -----------------------> No AUR offer; normal file-type handling; optional "Inspect with AUR"
      |-- Malformed(family, reason) -----> Show "Looks like a damaged <family> file: <reason>"; no Run/Install
      |-- Detected(result) --------------> Query RuntimeRegistry
                                             |-- plan_execution -> Err(NoRuntimeAvailable/ArchitectureUnknown)
                                             |     Show details panel + explicit "No runtime available" message;
                                             |     disable Run; optionally offer "Why?" explanation
                                             |-- plan_execution -> Ok(plan)  [FUTURE, only when runtime Available]
                                                   Show runtime, detected metadata, permission dialog,
                                                   then sandboxed launch
```

Today, because every built-in runtime is `Unavailable(NotImplemented)`, the
detected path always ends at the "no runtime available" state. This is the
happy path for the current milestone: accurate, honest reporting.

### 3.2 "Inspect with AUR" / properties panel

Available for any readable, bounded regular file. Display:

- **Detected format**: ecosystem label + `format.as_str()` (for example
  `Windows · pe32plus`).
- **Architecture**: `architecture.as_str()` or "not exposed by format" when
  `None` (APKs, ZIPs, Debian/RPM/XAR/DMG/CFB, fat Mach-O).
- **Kind**: format role (Executable / DynamicLibrary / Object / Package /
  Container / Unknown) with a caption clarifying that "Executable" describes
  the file format only, not Auralis OS support.
- **Entry point**: value in hex plus meaning (PE RVA, ELF virtual address,
  Mach-O `__TEXT` entry offset) when present.
- **Container entries**: count when present (ZIP entries, ar members, fat
  Mach-O slices, RPM index entries).
- **Raw machine value**: optional diagnostic detail behind an "advanced"
  expander.
- **Runtime status**: list candidates matching the format (and architecture if
  known) with each availability/reason.
- **Warnings**: for `Malformed`, show family + reason and state that the file
  was safely rejected; for `Unknown`, show that no supported signature matched.

Do not show a "Safe" badge. Structural validation is not a malware scan.

### 3.3 Runtime settings page (future-ready design)

A read-only "Compatibility Runtimes" page can already be specified:

- List each registry entry: display name, id, capability design intent, target
  formats/architectures, availability badge, and unavailability reason.
- All seven candidates currently appear as **Not implemented**; do not show
  "Installed" or toggles that imply functionality.
- Future runtime installation/configuration belongs to a separate component
  and must update availability only through a real runtime probe, never via a
  manual "mark available" switch.
- Host-requirement notes (for example Box64/FEX host architecture) belong in
  the detail view once a probe can distinguish `HostUnsupported`.

### 3.4 Permission dialog (future; NOT implemented)

When an execution backend exists and `plan_execution` returns `Ok(plan)`, show
a dialog before launch that:

- identifies the file (path/name) and runtime id;
- lists each requested category with specific scope and default-off toggles:
  - filesystem paths and read-only vs read-write;
  - network on/off plus destinations/ports if applicable;
  - process creation/children;
  - memory limit and CPU budget/priority;
- explains that denying a category may prevent the application from working;
- supports Remember / Allow once / Deny, with revocation available in settings;
- never hides a permission category requested by the runtime.

The dialog must map 1:1 to the future sandbox broker profile; it must not offer
permissions the enforcement layer cannot actually enforce.

## 4. Error and Status Copy Guidelines

| Situation | Suggested user-facing wording |
|-----------|-------------------------------|
| Detected PE/ELF/Mach-O/APK/package, runtime unavailable | "Detected as <format> (<architecture>). No available runtime can execute this format yet." |
| Detected container without architecture | "Detected as <format>. No runtime can be selected because this format does not expose a CPU architecture." |
| Malformed | "This file has a <family> signature but failed validation (<reason>). It was not treated as a valid file." |
| Unknown | "Unrecognized file format." |
| I/O not regular file | "Only regular files can be inspected; application bundles and folders are not unpacked yet." |
| I/O too large | "File exceeds the 256 MiB detection limit." |
| Future missing runtime | "No compatible runtime is installed." / "Runtime is disabled." / "Runtime is not supported on this host." |

Avoid labels such as "Supported", "Compatible", "Runnable", or "Emulation
ready" unless they are derived from an actual available runtime probe. Prefer
explicit triples: **Detected / Not executable yet / Reason**.

## 5. Desktop Touchpoints and Ownership

| Component | Current state | Planned responsibility |
|-----------|---------------|------------------------|
| Launcher (`desktop/launcher`) | Placeholder `mod.rs` | Route activated files to detection; show result/action state |
| File manager (`file-manager/rustyfiles-fork`) | Placeholder `mod.rs` | "Open with", "Inspect with AUR", drag/drop, reveal-in-folder |
| Settings (`desktop/settings`) | Placeholder `mod.rs` | Runtime status page, future permissions/revocation UI |
| Notifications (`desktop/notifications`) | Placeholder `mod.rs` | Non-blocking launch/denial/crash reports |
| Window manager/compositor | Placeholder `mod.rs` | Future sandboxed app window placement; no AUR coupling yet |
| Init/services (`userspace/init`, `userspace/services`) | Placeholder `mod.rs` | Future AUR broker service lifecycle and privilege separation |
| Shell (`userspace/shell`) | Placeholder `mod.rs` | Optional CLI inspect command mapping to the same API |

No files in these directories were modified for this design.

## 6. Content-Type Registration Considerations

- Register AUR as a content-sniffing helper rather than relying on extension
  claims; a `.txt` containing PE bytes must be reported as `pe32plus`, while an
  `.exe` containing text must be `Unknown` (both behaviors are tested).
- When a format maps to multiple ecosystems/roles (for example ZIP vs APK vs
  APKS vs XAPK), use the classifier's outcome, not a list of extensions.
- Icon extraction from embedded resources/manifests is not implemented; use
  generic per-format icons and label the format explicitly.
- Do not prompt to "install" a package format until installation flows exist;
  detection only reports that a package container is recognized.

## 7. Accessibility, Privacy, and Localization

- Detection result dialogs should be keyboard-navigable and announce the
  detected format/status text; avoid color-only availability badges.
- Detection reads the file locally and sends nothing over the network; UI copy
  should not imply cloud reputation/sandbox scanning.
- All strings should be localizable; machine-readable reason strings
  (`UnavailableReason::as_str()`, `MalformedReason`, etc.) stay stable for
  logs while UI text is translated.
- Logs should record format/status/errors, not file contents; path display
  should avoid leaking sensitive locations in notifications where possible.

## 8. Open Work Before Implementation

1. A Rust desktop/launcher integration crate or module that depends on
   `auralis-ur` (host-side; does not pull AUR into the kernel).
2. Wire the "Inspect" flow and honest disabled Run state to real UI components
   once those components exist.
3. Decide the future AUR broker service interface (IPC) between desktop and
   sandboxed runtime processes; this requires kernel process/IPC primitives not
   present today.
4. Add UI tests for Unknown/Malformed/Detected-unavailable states using the
   existing fixtures once a UI test harness exists.
5. Implement permission policy storage and revocation UX only together with
   the enforcement layer described in `docs/AUR_SECURITY_MODEL.md`.

---

*Desktop integration design version: 0.1*
*Last updated: 2026-12-23*
