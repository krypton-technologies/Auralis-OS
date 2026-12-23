# autoconf-toolchain-helper

Autoconf macros for configure scripts of builds that compile and link
freestanding programs with GCC or Clang, in C, C++, or both, native or cross.
They find the programs that the build runs, check that the toolchain is one
that the build works with and builds it correctly, set Clang up for the target,
and probe the toolchain for flags, so that a configuration that would not work
fails when configuring rather than when building.

## Using it

A project fetches the macros into a directory of its own, such as at a pinned
commit from its bootstrap script, and has aclocal look for them there:

```sh
git clone https://github.com/osdev0/autoconf-toolchain-helper.git \
    autoconf-toolchain-helper
(cd autoconf-toolchain-helper && git checkout -q <commit>)
autoreconf -fvi
```

```m4
AC_CONFIG_MACRO_DIRS([m4 autoconf-toolchain-helper])

TCH_GET_PROG([CC_FOR_TARGET], [cc], [tool])
TCH_GET_PROG([LD_FOR_TARGET], [ld], [tool], [no-err])
TCH_GET_PROG([OBJCOPY_FOR_TARGET], [objcopy], [tool])

TCH_TOOLCHAIN([CC_FOR_TARGET], [CFLAGS_FOR_TARGET], [],
    [LDFLAGS_FOR_TARGET], [set CC_FOR_TARGET to a cross compiler],
    [OBJCOPY_FOR_TARGET], [ELF], [lld])
TCH_COMPILER_VERSION([the kernel], [12], [16])

TCH_FLAGS([KERNEL], [the kernel], [x86_64], [x86_64-unknown-none-elf],
    [__x86_64__], [-m64], [-ffreestanding -fno-PIC -mcmodel=kernel],
    [-nostdlib -static], [
    TCH_DRIVER_HAS_COMPILE_FLAG([KERNEL], [-fno-stack-clash-protection])
    TCH_LINKER([KERNEL], [8], [2.38], [2.38])
    TCH_LINKER_HAS_FLAG([KERNEL], [--no-relax-gp])
    TCH_TEST_LINK([KERNEL], [script])
])
```

`TCH_FLAGS` sets `KERNEL_CFLAGS` and `KERNEL_LDFLAGS`, which the build then
compiles and links with, after the flags that the user gives. The macros in its
ninth argument check the toolchain with those flags and add to them.

A build with C++ names its C++ compiler and flags last in `TCH_TOOLCHAIN`, as
`[CXX], [CXXFLAGS]`, and its own C++ flags last in `TCH_FLAGS`, which then sets
`KERNEL_CXXFLAGS` too. The C++ compiler is checked as the C compiler is, and
links. The macros that compile probe the compiler of the language that
`AC_LANG` has, and add to its flags:

```m4
    AC_LANG_PUSH([C++])
    TCH_DRIVER_HAS_COMPILE_FLAG([KERNEL], [-fno-rtti])
    AC_LANG_POP([C++])
```

A build in C++ alone leaves the C compiler and its flags blank.

## Files

- `tch_toolchain.m4`: `TCH_TOOLCHAIN`, `TCH_FLAGS`, and the checks that run
  within them.
- `tch_compiler_version.m4`: `TCH_COMPILER_VERSION`.
- `tch_get_prog.m4`: `TCH_GET_PROG`, which finds a program the user names, or
  else a default, as an absolute path.
- `tch_rel2abs.m4`: `TCH_REL2ABS`, which `TCH_GET_PROG` uses to make paths
  absolute.

Each macro is documented in a comment above its definition.

## Macros

- `TCH_TOOLCHAIN` names the variables that hold the compiler, its flags, and
  the linker, if the build runs it directly, and the commands that the build
  runs on what is linked, and the object format to build and the linker for
  Clang to link with, and those of a C++ compiler, if any. It tells GCC from
  Clang, and refuses other compilers, and those and the LLVM commands older
  than the oldest that the macros work with (see Requirements).
- `TCH_COMPILER_VERSION` refuses compilers older than a minimum, or refused by
  a minimum of `none`.
- `TCH_FLAGS` sets the flags of what is built, checks that each compiler works
  with them, targets the architecture, where its macro is given, and emits the
  object format, where `TCH_TOOLCHAIN` names one, going by an object that it
  compiles, and runs the checks given.
- `TCH_LINKER` checks that the linker is GNU ld, gold, or LLD, for ELF builds,
  and not older than a minimum, that the compiler runs the linker that
  `-fuse-ld` asks for, has Clang link where it would hand the link over to
  another compiler driver, and gives LTO what Clang leaves out of LTO objects,
  as Clang gives it to the compiler that it runs.
- `TCH_MIN_DRIVER_GNU_AS` checks the GNU as that each compiler runs.
- `TCH_TEST_LINK` links a test program, with a part from each compiler, with
  the flags, and stops where the linker links it wrongly, as some do without
  failing, where the commands that the build runs on what is linked do not take
  it, or where it links only without LTO. With `script`, it also checks that
  the linker follows linker scripts. Where it links wrongly or not at all, it
  builds with the failed-link retry flags given, if any, where that links
  correctly
  (e.g. `-Wa,-mno-relax -mno-relax`, as some linkers misalign or do not link
  code left to linker relaxation). `TCH_TEST_LINK_WITH` does the same with
  other C flags, and `TCH_TEST_LINK_SCRIPT` links sources of the build's own
  with its own linker script.
- `TCH_DRIVER_HAS_COMPILE_FLAG`, `TCH_DRIVER_COMPILES_WITH`,
  `TCH_DRIVER_FIRST_ACCEPTED_COMPILE_FLAG`, `TCH_DRIVER_HAS_LINK_FLAG`,
  `TCH_LINKER_HAS_FLAG`, `TCH_LINKER_HAS_Z_FLAG`, and `TCH_DRIVER_LINKS_WITH`
  add flags that the compiler or the linker takes, or with which the test
  program still links correctly.
- `TCH_PACK_RELATIVE_RELOCS` packs relative relocations where the linker can,
  and the test program still links correctly.
- `TCH_DRIVER_COMPILES_SOURCE` and `TCH_DRIVER_ELF_FLAGS` are for checks of a
  project's own, such as of what a flag does that some compilers take and
  ignore.
- `TCH_TOOL` checks a command that the build runs, such as objcopy or nasm,
  against a minimum for what it is.
- `TCH_PATH_CHARACTER` stops where a path holds a character that the build
  cannot take.

## Requirements

Autoconf 2.70 or later, or an aclocal that knows `AC_CONFIG_MACRO_DIRS`, a
POSIX shell and utilities, such as `awk`, `grep`, `od`, and `sed`, and GCC 4.8
or Clang 6 or later, with GNU ld, gold, or LLD 6 or later, and of the LLVM
tools that the macros know, those of LLVM 6 or later.
