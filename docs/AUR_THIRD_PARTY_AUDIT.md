# AUR Third-Party Runtime Audit

**Audit date:** 2026-12-23
**Scope:** Wine, QEMU (user-mode emphasis), Box64, FEX, Android ART (and Bionic
context), and Darling as the macOS compatibility candidate.
**Status of all reviewed projects:** **NOT bundled, linked, installed, or
integrated.** They appear only as `Unavailable(NotImplemented)` descriptors in
the AUR runtime registry. No source or binaries from these projects are
redistributed in this repository.

> This is an engineering and license-compliance review based on primary
> upstream files retrieved on 2026-12-23. It is not legal advice; distribution
> plans should be reviewed against the exact upstream revision being shipped.

## 1. Method and Primary Sources

GitHub repository metadata (`https://api.github.com/repos/<owner>/<repo>`) was
queried for license metadata and default branches. License texts, notices, and
documentation were then fetched from upstream raw URLs on the default branch:

| Project | Primary files read (2026-12-23) | Key observation |
|---------|---------------------------------|-----------------|
| Wine | `github.com/wine-mirror/wine`: `LICENSE`, `README.md`, `COPYING.LIB` | `LICENSE`: GNU LGPL v2.1 **or any later version**. README: runs Windows binaries on Unix using Unix/X11/Mac APIs; configure/make; X11 development headers listed as a basic requirement. |
| QEMU | `github.com/qemu/qemu`: `LICENSE`, `COPYING`, `docs/user/main.rst`, `docs/devel/build-system.rst`, `docs/about/build-platforms.rst` | `LICENSE`: QEMU as a whole GPL v2; per-file licenses compatible with GPLv2 (TCG mostly BSD/MIT, some GPLv2); `bsd-user/`, `linux-user/`, `hw/vfio/`, `hw/xen/xen_pt*` are GPLv2-only for contributors since July 2013; firmware has separate licenses. `docs/user/main.rst`: user-mode relies on a generic syscall translator and host kernel for signal emulation; Linux supported. Build uses Meson/Python (minimum Python 3.9 noted in build-platforms). |
| Box64 | `github.com/ptitSeb/box64`: `LICENSE`, `README.md` | MIT License. README: runs x86_64 Linux programs on **non-x86_64 Linux** hosts such as Arm; 64-bit little-endian host and native 64-bit host libraries required because calls are directly translated; DynaRec for Arm/RISC-V/LoongArch. |
| FEX | `github.com/FEX-Emu/FEX`: `LICENSE`, `Readme.md`, `CMakeLists.txt` | MIT License. Readme: emulates x86 programs on **ARM64 Linux**; requires ARMv8.0-A or newer with FEAT_FP and FEAT_CRC32; tested on Arch/Fedora/openSUSE/Ubuntu; an x86-64 RootFS is required; forwards calls to host libraries (OpenGL/Vulkan). CMake minimum 3.14; C/C++/ASM project. |
| Android ART / Bionic | `android.googlesource.com/platform/art`: `NOTICE`; `platform/bionic`: `libc/NOTICE`, `README.md` | ART NOTICE: Apache License 2.0 (Android Open Source Project). Bionic README: Android's C library, math library, and dynamic linker; `libc/NOTICE` contains BSD-style notices from multiple upstreams in addition to AOSP licensing. |
| Darling | `github.com/darlinghq/darling`: `LICENSE`, `README.md` | GNU GPL v3. README: runs macOS applications on Linux; `darlingserver` implements Mach IPC, POSIX, and Darwin syscall interfaces on top of Linux; CMake build; Linux Swift toolchain needed for Swift framework overlays; optional `binfmt_misc` integration is host-facing. |

Additional repository metadata observations: GitHub API reports `wine` and
`qemu` license as `NOASSERTION`/`Other` because of mixed per-file licensing;
the `LICENSE`/`COPYING` files above are authoritative starting points. Box64 and
FEX report `MIT`; Darling reports `GPL-3.0`.

## 2. Per-Project Audit

### 2.1 Wine

| Dimension | Assessment |
|-----------|------------|
| **License** | GNU LGPL-2.1-or-later (`LICENSE`; LGPL text in `COPYING.LIB`). Weak copyleft: distribution of Wine requires preserving license/notices, providing corresponding source for LGPL components, and allowing relinking/replacement of the library; modifications to LGPL-covered files must stay LGPL. Some files/third-party libraries in the tree have their own compatible licenses that must be checked per file. |
| **Language / build** | C. Configure/make build. X11 development headers are listed as a basic requirement in the README; additional optional libraries are detected at configure time. |
| **Host/kernel interface needs** | Assumes a Unix-like host with a dynamic loader, threads, `mmap`, signals, filesystem semantics, and Unix/X11/Mac graphics/windowing equivalents. It implements the Windows API in userspace rather than needing a Windows kernel. Auralis OS currently exposes none of the required process/memory/graphics/audio/syscall infrastructure, so Wine cannot run unmodified on today's kernel. |
| **Dependencies** | External host libraries for graphics/windowing, fonts, audio, and configuration checks; PE side also needs cross-compilation tooling (e.g. MinGW/LLVM) to build the Windows-format modules. Running applications assumes a Wine prefix and a working userspace graphics/audio stack. |
| **Integration difficulty** | **Very high.** Requires a Linux/POSIX-compatible syscall and loader surface, graphics/audio subsystems, a large build, and a sandbox broker above it. A hypothetical port to a non-Linux Auralis ABI would be a large downstream fork, which also increases LGPL maintenance obligations. |
| **Security** | Very large attack surface: parses untrusted PE/Windows resources and implements Win32 APIs, plus a server process and graphics drivers. Wine is not a security sandbox; Windows malware would run with whatever host access the runtime has. Must run as an unprivileged, sandboxed process with default-deny filesystem/network. |
| **Decision** | Registered as `wine` (`pe32`, `pe32plus`; x86_64, x86), marked `Unavailable(NotImplemented)`. Not integrated. |

### 2.2 QEMU (user-mode)

| Dimension | Assessment |
|-----------|------------|
| **License** | QEMU as a whole is GPL v2 (`COPYING`). `LICENSE` notes that individual files carry compatible licenses: TCG is mostly BSD/MIT (some parts GPLv2), and `linux-user/`/`bsd-user/` are GPLv2-only for contributors since July 2013. Firmware files shipped with full QEMU have separate licenses. Distributing a QEMU binary triggers GPL source-provision obligations and requires preserving per-file notices; GPLv2-only parts cannot be relicensed. |
| **Language / build** | C; build uses Meson in a Python virtual environment; documented minimum Python 3.9 (as of current docs); additional host build dependencies are checked at configure time. |
| **Host/kernel interface needs** | QEMU user-mode (`linux-user`) is not a standalone OS abstraction: `docs/user/main.rst` describes a generic guest-to-host syscall translator and reliance on the host kernel for signal emulation (`clone`, signal masks, etc.). It targets hosts such as Linux. Auralis would need a compatible host syscall/POSIX layer for linux-user, or a new user-mode frontend. |
| **Dependencies** | Meson/Python build tooling; host libraries per configure; a guest Linux root filesystem/sysroot for real Linux programs; dynamic loader and syscall ABI expected by the guest. |
| **Integration difficulty** | **High** (user-mode); full-system QEMU is a separate, larger integration with firmware/device models. Even user-mode requires substantial Linux syscall compatibility on Auralis before it could start a guest binary. |
| **Security** | Emulator/JIT and guest syscall translation process untrusted binaries; bugs can escape into the host process. Must be sandboxed with strict permissions. GPLv2 compliance is an additional distribution constraint. |
| **Decision** | Registered as `qemu-user` (`elf32`, `elf64`; broad guest architecture list), `Unavailable(NotImplemented)`. Not integrated. |

### 2.3 Box64

| Dimension | Assessment |
|-----------|------------|
| **License** | MIT (`LICENSE`). Permissive: preserve copyright and permission notice in copies/substantial portions; no copyleft. |
| **Language / build** | C; upstream maintains build instructions in `docs/COMPILE.md`; README links them. Host requirement is the key constraint. |
| **Host/kernel interface needs** | Runs **x86_64 Linux programs on non-x86_64 Linux hosts** (e.g., 64-bit little-endian Arm; also RISC-V/LoongArch DynaRec paths). Requires a 64-bit little-endian host and native 64-bit host libraries because x86_64 calls are directly translated to host calls. That means Linux dynamic loading, signals, memory mapping, and a host libc ecosystem. **On the current x86_64 initial AUR target Box64 is not applicable as a guest translator** (it would be a same-architecture host with no translation role). |
| **Dependencies** | Host C toolchain and host runtime libraries (README: direct translation of x86_64 calls to native libraries); target applications rely on an x86_64 userland/root filesystem with native libraries. |
| **Integration difficulty** | **High** for an eventual ARM64/RISC-V Auralis port: needs a Linux-compatible host ABI, dynamic loader, native library set, and signal/memory semantics; unavailable on x86_64 initial target. |
| **Security** | Loads and translates guest code, handles untrusted binaries and native-library thunks; must run sandboxed. Permissive license is favorable, but technical porting cost is high. |
| **Decision** | Registered as `box64` (`elf64`, guest x86_64), `Unavailable(NotImplemented)`; future probe must also report `HostUnsupported` on x86_64 hosts. Not integrated. |

### 2.4 FEX

| Dimension | Assessment |
|-----------|------------|
| **License** | MIT (`LICENSE`). Permissive; preserve copyright/notice. |
| **Language / build** | C/C++/ASM, CMake minimum 3.14; LLVM/Clang-oriented toolchain options in `CMakeLists.txt`. |
| **Host/kernel interface needs** | Emulates 32-bit and 64-bit x86 on **ARM64 Linux**. Readme requires ARMv8.0-A or newer with FEAT_FP and FEAT_CRC32; tested Linux distributions listed; requires an x86-64 RootFS (`FEXRootFSFetcher`). Uses JIT/code cache and forwards API calls to host libraries (OpenGL/Vulkan thunks). Thus it is **not usable on the current x86_64 AUR target** and needs a Linux-like ARM64 host environment. |
| **Dependencies** | ARM64 Linux host, x86-64 root filesystem, C/C++ build toolchain and CMake 3.14+, LLVM-related build options; host graphics/Vulkan libraries for thunked applications. |
| **Integration difficulty** | **Very high** for Auralis: ARM64 host requirement plus Linux syscall/loader ABI, rootfs handling, JIT, and thunk integration. |
| **Security** | JIT engine and thunk mechanism process untrusted x86 code and call host libraries; bugs can compromise the runtime process. Must be sandboxed; RootFS assets also have their own licensing. |
| **Decision** | Registered as `fex` (`elf32`, `elf64`; guest x86/x86_64), `Unavailable(NotImplemented)`; future probe must report `HostUnsupported` on x86_64 hosts. Not integrated. |

### 2.5 Android ART (with Bionic/Android context)

| Dimension | Assessment |
|-----------|------------|
| **License** | ART `NOTICE` is Apache License 2.0 (AOSP). Apache-2.0 requires including license/NOTICE, stating changes, and provides a patent grant. Bionic's `libc/NOTICE` contains numerous BSD-style notices in addition to AOSP code, so it is not a single-license drop-in. |
| **Language / build** | C++/Java/assembly; built inside the Android Open Source Project build system, not as a standalone tarball. |
| **Host/kernel interface needs** | ART is not a standalone PE/ELF-style runtime: it depends on Android's Bionic libc and dynamic linker (README: Android's C library, math library, dynamic linker), Android runtime libraries, `dex2oat`/AOT or interpreter paths, a managed-app runtime (zygote/app-process model), and Android framework APIs for real applications. It assumes a Linux/Android kernel ABI (memory mapping, signals, futexes, clocks, low-address-space constraints on 32-bit, optional binder/ashmem depending on app surface). Running real APKs also needs framework/system services, not just ART. |
| **Dependencies** | Core AOSP components (Bionic, libnativehelper, libbase/ICU/etc.), Android build system and prebuilt toolchains, Android framework libraries, and an app rootfs; JNI native libraries per app. |
| **Integration difficulty** | **Very high / out of scope near-term.** Porting an Android userspace stack to Auralis is a large OS-compatibility project far beyond bundling a binary, and APK detection alone provides no architecture (APKs may contain multiple ABIs) or framework information. |
| **Security** | Android's model assumes app sandboxing (UID isolation, SELinux, seccomp, binder permissions). Transplanting ART without those Android platform security mechanisms would be insecure; app surface is huge. Must not be presented as sandboxed by AUR until an equivalent enforcement layer exists. |
| **Decision** | Registered as `android-art` (`apk`, `apkset`, `xapk`; guest aarch64/arm/x86_64/x86), `Unavailable(NotImplemented)`. Not integrated. |

### 2.6 Darling (macOS candidate)

| Dimension | Assessment |
|-----------|------------|
| **License** | GNU GPL v3 (`LICENSE`). Strong copyleft with source-provision obligations for distributed binaries/derivative works; GPLv3 imposes additional terms (e.g., anti-tivoization/patent provisions). Bundling it in an OS image requires a deliberate licensing decision and compliance process; it cannot be relicensed into AUR's MIT/Apache-2.0 core. |
| **Language / build** | C/C++; CMake build; README notes a Linux Swift toolchain is needed to build the Swift framework overlays (e.g., `Combine.framework`); optional PowerPC/i386 emulation components use additional cross-toolchains. |
| **Host/kernel interface needs** | Built for **Linux**: README states `darlingserver` implements Mach IPC, POSIX, and Darwin syscall interfaces on top of Linux, and desktop integration/`binfmt_misc` are Linux-oriented. Requires Linux kernel features (syscalls, signals, ptrace-like/process control, memory semantics) and a substantial macOS userspace reimplementation. Not portable to Auralis without a Linux-compatibility layer or major port. |
| **Dependencies** | Linux host, CMake, compilers, Swift toolchain for overlays, macOS framework reimplementations inside the repo, plus Apple SDK compatibility expectations at runtime. |
| **Integration difficulty** | **Very high.** Large runtime, Linux-specific server design, strong copyleft, and macOS API/framework coverage is incomplete for many apps. |
| **Security** | Huge syscall/API mediation surface and macOS binary parsing; must be sandboxed. The `darlingserver`/host integration must not receive ambient privileges. |
| **Decision** | Registered as `darling` (`macho64`, `machofat`; x86_64), `Unavailable(NotImplemented)`. Not integrated; license is a significant obstacle for OS bundling. |

## 3. Cross-Project Comparison

| Project | SPDX-style license | Primary host | Guest formats | Kernel/ABI needs on Auralis | Integration difficulty | Bundled today? |
|---------|--------------------|--------------|---------------|-----------------------------|------------------------|----------------|
| Wine | LGPL-2.1-or-later | Unix-like (X11/Mac) | PE32/PE32+ | POSIX-like syscalls, loader, threads, mmap, signals, graphics/audio | Very high | No |
| QEMU user-mode | GPL-2.0 overall (per-file; `linux-user` GPLv2-only) | Linux (user-mode) | ELF32/ELF64 + others | Linux syscall/signal host ABI translator + guest rootfs | High | No |
| Box64 | MIT | Non-x86_64 Linux (e.g. ARM64 LE) | ELF64 x86_64 | Linux dynamic loader/libc, mmap/signals; not applicable on x86_64 host | High (ARM64 future) | No |
| FEX | MIT | ARM64 Linux (ARMv8.0-A+) | ELF32/ELF64 x86/x86_64 | Linux ABI, ARM64 host, x86-64 RootFS, JIT/thunks | Very high | No |
| Android ART | Apache-2.0 (ART); BSD/Apache mix in Bionic | Android/Linux | APK/APKS/XAPK (via Android stack) | Bionic + Android framework + kernel ABI | Very high | No |
| Darling | GPL-3.0 | Linux | Mach-O 64/fat | Linux kernel + darlingserver Mach/POSIX/Darwin emulation | Very high | No |

## 4. Licensing and Distribution Position

1. **AUR Core today is clean.** `auralis-ur` contains no third-party crate
   dependencies and no third-party source code; its `Cargo.lock` has only the
   `auralis-ur` package. Project licensing remains dual Apache-2.0 + MIT (see
   `THIRD_PARTY_LICENSES.md`).
2. **No runtime payloads are shipped.** The seven registry entries are names,
   format lists, architecture lists, and `Unavailable(NotImplemented)` status
   only. No Wine/QEMU/Box64/FEX/ART/Darling binaries or sources are present.
3. **Before any future bundling**, a release gate must:
   - pin the exact upstream revision and inventory all per-file/third-party
     licenses inside it (especially Wine's bundled libraries, QEMU firmware and
     GPLv2-only directories, Bionic notices);
   - satisfy source-provision and notice obligations for LGPL/GPL/Apache
     components (license text, NOTICE files, corresponding source/relinkable
     form where required, written offer/mirroring as applicable);
   - keep GPL/LGPL code out of AUR Core's MIT/Apache-2.0 library via separate
     processes and documented distribution boundaries, without claiming legal
     conclusions beyond engineering compliance;
   - record the decision in `THIRD_PARTY_LICENSES.md` and ship notices with the
     OS image;
   - confirm trademark/naming rules (QEMU is a trademark; project names/logos
     may have usage policies).
4. **Preferred order from a technical/licensing standpoint (recommendation
   only):** start with a first-party native ELF loader (Linux ELF investigation)
   once kernel primitives exist; evaluate QEMU user-mode or Wine later only if
   their host ABI requirements can be met through a sandboxed compatibility
   layer; treat Box64/FEX as future non-x86_64 host options; treat ART and
   Darling as long-term/out-of-scope until a full userspace/framework strategy
   and license decision exist.
5. **Security prerequisite is identical for all candidates:** none should be
   integrated directly into AUR Core or the kernel; each must run as a separate
   sandboxed process behind the planned permission broker described in
   `docs/AUR_SECURITY_MODEL.md`.

## 5. Unresolved Questions / Follow-Ups

- Confirm exact upstream versions to evaluate if/when integration starts; this
  audit is against default branches on 2026-12-23.
- Obtain legal review for distributing LGPL/GPL runtimes with Auralis OS and
  for any proposed static/combined distribution.
- Investigate whether a future Auralis host ABI could support QEMU/Wine without
  a full Linux compatibility layer; this is a kernel/userspace architecture
  question outside the current AUR foundation.
- Re-audit transitive dependencies and license notices before shipping any
  runtime or RootFS image.

---

*Third-party audit version: 0.1*
*Last updated: 2026-12-23*
