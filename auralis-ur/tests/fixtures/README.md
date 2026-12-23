# AUR Detection Test Fixtures

These files are used by `auralis-ur` unit and integration tests. They exist to
prove content-based detection and structural validation. They are **not**
evidence that any format can be executed on Auralis OS.

## Honest provenance summary

| Category | Count | Files | Meaning |
|----------|------:|-------|---------|
| Real toolchain output | 5 | `elf64_x86_64_real.o`, `elf64_x86_64_real_executable`, `elf64_x86_64_real_shared.so`, `pe32plus_x86_64_real.exe`, `pe32plus_x86_64_real.dll` | Genuine ELF64/PE32+ binaries emitted by `rustc` + `rust-lld` on the development machine. They are minimal test programs (no imports, no console output), not real-world applications. |
| Derived from real toolchain output | 1 | `appimage64_x86_64_synthetic.appimage` | The real ELF64 executable above with only the AppImage `AI` type marker patched into `EI_PAD`. It has no embedded SquashFS payload and is **not** a runnable AppImage. |
| Real ZIP container structure | 6 | `apk_valid.apk`, `apks_valid.apks`, `xapk_valid.xapk`, `zip_plain.zip`, `zip_empty.zip`, `malformed_zip_bad_central_directory.zip` | Built with .NET `ZipArchive`, so ZIP local headers, central directory, EOCD and comments are genuine ZIP structures. The *payloads* are synthetic placeholder entries, not real Android packages. |
| Synthetic structured examples | All remaining files | See table below | Minimal binary layouts written directly from the public format specifications to exercise specific header/validation paths. They are not produced by platform SDKs or distro packaging tools. |
| Malformed/derived fixtures | Several files | Names beginning with `malformed_` | Deliberately corrupted variants of the synthetic layouts, or truncated/corrupted ZIP/ar data. |

There are **no** real-world Windows applications, macOS bundles, Android APKs
from a store, or Debian/RPM packages from a Linux distribution committed as
fixtures. The optional Windows-only integration test
`host_notepad_pe_detected_when_available` reads the host's
`%SystemRoot%\System32\notepad.exe` when present and silently skips otherwise;
that file is not committed.

## Fixture catalogue

### Real toolchain output (`generate_real_fixtures.ps1`)

Source files are `tools/real_elf.rs` and `tools/real_pe.rs`.

| File | Produced by | Detection expectation |
|------|-------------|-----------------------|
| `elf64_x86_64_real.o` | `rustc --target x86_64-unknown-none --emit=obj` | `ELF64`, x86_64, `Object`, no entry point |
| `elf64_x86_64_real_executable` | `rust-lld -flavor gnu -m elf_x86_64` linked at `_start` | `ELF64`, x86_64, `Executable`, entry point present |
| `elf64_x86_64_real_shared.so` | `rust-lld -flavor gnu -m elf_x86_64 -shared` | `ELF64`, x86_64, `DynamicLibrary`, entry point present |
| `pe32plus_x86_64_real.exe` | `rustc --target x86_64-pc-windows-gnu --emit=obj`, `rust-lld -flavor link /entry:mainCRTStartup /subsystem:console /nodefaultlib` | `PE32+`, x86_64, `Executable`, entry point RVA present |
| `pe32plus_x86_64_real.dll` | same object linked with `/dll /noentry /nodefaultlib` | `PE32+`, x86_64, `DynamicLibrary`, no entry point (`AddressOfEntryPoint` is 0) |
| `appimage64_x86_64_synthetic.appimage` | real ELF64 executable with bytes 8..11 patched to `41 49 02` | `AppImage`, x86_64, `Package`, entry point present |

### Synthetic PE

| File | Content | Detection expectation |
|------|---------|-----------------------|
| `pe32_x86.exe` | PE32 header, x86 machine, one section | `PE32`, x86, `Executable`, entry RVA `0x1000` |
| `pe32plus_x86_64_synthetic.exe` | PE32+ header, x86_64 machine, one section | `PE32+`, x86_64, `Executable`, entry RVA `0x1000` |
| `pe32plus_arm64_dll.dll` | PE32+ header, ARM64 machine, DLL characteristic | `PE32+`, aarch64, `DynamicLibrary`, entry RVA `0x1000` |
| `malformed_pe_truncated_header.exe` | MZ + PE signature, cut off before full COFF/optional header | `Malformed(Pe, Truncated)` |
| `malformed_pe_bad_optional_magic.exe` | Unknown optional-header magic (`0x0999`) | `Malformed(Pe, InvalidHeader)` |
| `malformed_pe_section_out_of_bounds.exe` | Section raw-data pointer/size past EOF | `Malformed(Pe, OutOfBounds)` |

### Synthetic ELF

| File | Content | Detection expectation |
|------|---------|-----------------------|
| `elf32_arm` | ELF32 little-endian ARM executable, one program header | `ELF32`, arm, `Executable`, entry `0x10000` |
| `elf64_ppc64_be.o` | ELF64 big-endian PowerPC64 relocatable object | `ELF64`, powerpc64, `Object`, no entry point |
| `malformed_elf_bad_class` | ELF identification with invalid class byte | `Malformed(Elf, InvalidHeader)` |
| `malformed_elf_truncated_program_headers` | Program header table extends past EOF | `Malformed(Elf, OutOfBounds)` |

### Synthetic Mach-O

| File | Content | Detection expectation |
|------|---------|-----------------------|
| `macho64_x86_64_exec_synthetic` | 64-bit little-endian thin Mach-O executable with `LC_MAIN` | `MachO64`, x86_64, `Executable`, entry offset `0x1000` |
| `macho64_arm64_dylib_synthetic` | 64-bit little-endian thin Mach-O dylib, no load commands | `MachO64`, aarch64, `DynamicLibrary`, no entry |
| `macho32_ppc_be.o` | 32-bit big-endian Mach-O object | `MachO32`, powerpc, `Object`, no entry |
| `macho_fat_universal` | Fat Mach-O wrapper around the x86_64 and arm64 thin slices | `MachOFat`, architecture `None`, 2 container entries, `Executable` (from first slice) |
| `malformed_macho_bad_load_commands` | Thin Mach-O whose load command size runs past `sizeofcmds` | `Malformed(MachO, InvalidLoadCommands)` |
| `java_class.cafebabe` | Java class file: same `0xCAFEBABE` magic as big-endian fat Mach-O | `Unknown` (must not be misclassified as Mach-O) |

### ZIP / Android / malformed ZIP

| File | Content | Detection expectation |
|------|---------|-----------------------|
| `zip_plain.zip` | Real ZIP with two entries, no Android markers | `Zip`, `Container`, 2 entries |
| `zip_empty.zip` | Real ZIP with zero entries | `Zip`, `Container`, 0 entries |
| `apk_valid.apk` | Real ZIP containing `AndroidManifest.xml` (placeholder bytes) | `APK`, `Package`, 4 entries |
| `apks_valid.apks` | Real ZIP containing `toc.pb` and `.apk` entries | `APK Set`, `Package`, 3 entries |
| `xapk_valid.xapk` | Real ZIP containing `manifest.json` and `.apk` entries | `XAPK`, `Package`, 3 entries |
| `malformed_zip_truncated.apk` | Truncated ZIP without a complete EOCD | `Malformed(Zip, Truncated)` |
| `malformed_zip_bad_central_directory.zip` | Valid ZIP with corrupted central-directory offset | `Malformed(Zip, InvalidZipStructure)` |

### Packages and containers

| File | Content | Detection expectation |
|------|---------|-----------------------|
| `deb_valid.deb` | Synthetic `ar` with `debian-binary` (`2.0\n`), `control.tar.gz`, `data.tar.gz` members (gzip header bytes only) | `Deb`, `Package`, 3 members |
| `ar_valid_non_deb.a` | Valid `ar` whose first member is not `debian-binary` | `Unknown` |
| `ar_empty_valid.a` | Valid zero-member `ar` archive | `Unknown` |
| `malformed_ar_partial_header.a` | `ar` magic followed by an incomplete member header | `Malformed(Ar, Truncated)` |
| `malformed_deb_bad_version.deb` | `debian-binary` declares `3.0\n` | `Malformed(Deb, UnsupportedVariant)` |
| `rpm_valid.rpm` | Synthetic RPM lead + header with zero index entries | `RPM`, `Package`, 0 index entries |
| `cfb_valid.cfb` | Synthetic OLE Compound File Binary (v3, 512-byte sectors, Root Entry) | `CFB`, `Container` |
| `xar_valid.pkg` | Synthetic XAR header, version 1, with a TOC length field (no real XML TOC) | `XAR`, `Package` |
| `dmg_valid.dmg` | Synthetic UDIF image ending in a 512-byte `koly` trailer | `DMG`, `Package` |
| `malformed_dmg_bad_version.dmg` | UDIF trailer with version 3 instead of 4 | `Malformed(Dmg, InvalidHeader)` |

### Unknown, empty, and extension spoofing

| File | Content | Detection expectation |
|------|---------|-----------------------|
| `unknown.bin` | 64 bytes with no known signature | `Unknown` |
| `empty.bin` | Zero bytes | `Unknown` |
| `spoofed_pe_as_text.txt` | Exact copy of `pe32plus_x86_64_synthetic.exe` under a `.txt` name | Detected as `PE32+`; extension ignored |
| `spoofed_text_as_exe.exe` | Plain ASCII text under an `.exe` name | `Unknown`; extension ignored |

## Regenerating

Requires Windows PowerShell 5.1+ (or PowerShell 7) and a Rust toolchain with the
`x86_64-unknown-none` and `x86_64-pc-windows-gnu` targets for the real fixtures.

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File auralis-ur\tools\generate_fixtures.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File auralis-ur\tools\generate_real_fixtures.ps1
```

`generate_fixtures.ps1` is deterministic in layout, though ZIP entry timestamps
may differ between runs. `generate_real_fixtures.ps1` records minimal source
files alongside the generator so the toolchain-produced fixtures can be rebuilt
and audited.
