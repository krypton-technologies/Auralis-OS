# TCH_TOOLCHAIN(compiler variable, C flags variable, [linker variable],
#               linker flags variable, [wrong target hint],
#               [tool variables], [object format], [Clang linker],
#               [C++ compiler variable], [C++ flags variable])
# Names the variables that hold the target toolchain and the flags given for
# it, sets TCH_<compiler variable>_IS_CLANG to yes or no, and defines the shell
# functions that the checks use, which leave out of the flags given what would
# have the checks fail or leave files behind, as tch_flags_without does for
# "probe". Where no linker is named, the compiler links. A C++ compiler, where
# one is named, is checked and set up as the compiler is, and links in its
# place. The hint is what to tell the user where a compiler other than Clang
# targets another architecture, which it may call $tch_arch. The tools are the
# variables, whose names start as the commands' do, of the nm, objcopy,
# objdump, readelf, size, and strip that the build runs on what the linker
# links. TCH_FLAGS checks that compilers emit objects of the format, ELF, PE,
# or Mach-O. The Clang linker is what Clang links with where the compiler links
# and the flags pick none, as -fuse-ld takes it (e.g. lld), as Clang's own
# default runs the system's linker, which a cross build cannot use.
#
# The macros below compile with the compiler of the language that AC_LANG has,
# C or C++, and add to <VAR>_CFLAGS or <VAR>_CXXFLAGS, as in
# AC_LANG_PUSH([C++]) TCH_DRIVER_HAS_COMPILE_FLAG([KERNEL], [-fno-rtti])
# AC_LANG_POP([C++]). A project's own checks may use them, and, of what starts
# with tch_, $tch_name, what is being checked, $tch_ld_name, its linker, and
# tch_capture, tch_why_failed, and tch_cc_run. The rest is private.
# _TCH_ARG10(arguments)
# The tenth of the arguments, or nothing, found by shifting, as OpenBSD's m4
# takes $10, which m4_argn uses too, for $1 and a 0.
m4_define([_TCH_ARG10], [m4_car(m4_shift3(m4_shift3(m4_shift3($@))))])

AC_DEFUN([TCH_TOOLCHAIN], [
AC_REQUIRE([AC_PROG_GREP])
AC_REQUIRE([AC_PROG_EGREP])
AC_REQUIRE([AC_PROG_SED])
AC_REQUIRE([AC_PROG_AWK])
AC_CHECK_PROG([TCH_OD_FOUND], [od], [yes])
AS_IF([test "x$TCH_OD_FOUND" != "xyes"],
    [AC_MSG_ERROR([od not found, please install od before configuring])])
m4_ifblank([$1],
    [tch_c_cc=""
     tch_c_flags_name=""
     tch_c_flags=""],
    [tch_c_cc="$$1"
     tch_c_flags_name="$2"
     tch_c_flags="$$2"])
m4_ifblank([$9],
    [tch_cxx_cc=""
     tch_cxx_flags_name=""
     tch_cxx_flags=""],
    [tch_cxx_cc="$$9"
     tch_cxx_flags_name="_TCH_ARG10($@)"
     tch_cxx_flags="$_TCH_ARG10($@)"])
m4_ifblank([$3],
    [tch_ld=""
     tch_ld_name="the linker"],
    [tch_ld="$$3"
     tch_ld_name="$$3"])
tch_ldflags_name="$4"
tch_ldflags="$$4"
tch_wrong_hint='$5'
tch_tools="$6"
tch_format="$7"
tch_clang_ld="$8"
tch_check_script=0
tch_c_clang=""
tch_cxx_clang=""
# Some tools leave temporary files behind when killed, as GCC 4.8's collect2
# does where a check stops reading it: keep them where configure removes them.
tch_tmpdir="$(pwd)/conf$$.tch"
mkdir -p "$tch_tmpdir" && TMPDIR="$tch_tmpdir" && export TMPDIR

tch_c_is_clang=""
tch_cxx_is_clang=""
tch_c_version=""
tch_cxx_version=""
m4_ifnblank([$1], [
AC_MSG_CHECKING([whether $tch_c_cc is Clang])
AS_IF([$tch_c_cc --version 2>/dev/null | $GREP -q '^Target: '],
    [tch_c_is_clang="yes"],
    [tch_c_is_clang="no"])
AC_MSG_RESULT([$tch_c_is_clang])
TCH_$1_IS_CLANG="$tch_c_is_clang"
AC_SUBST([TCH_$1_IS_CLANG])
])
m4_ifnblank([$9], [
AC_MSG_CHECKING([whether $tch_cxx_cc is Clang])
AS_IF([$tch_cxx_cc --version 2>/dev/null | $GREP -q '^Target: '],
    [tch_cxx_is_clang="yes"],
    [tch_cxx_is_clang="no"])
AC_MSG_RESULT([$tch_cxx_is_clang])
TCH_$9_IS_CLANG="$tch_cxx_is_clang"
AC_SUBST([TCH_$9_IS_CLANG])
])

# Make the compiler of a language, c or cxx, the one that the checks run:
# tch_cc, with tch_cflags, its flags given, tch_clang, its Clang target,
# tch_lang, its language for -x, and tch_suffix, that of its flags.
tch_driver() {
    if test "x$[1]" = "xcxx"; then
        tch_cc="$tch_cxx_cc"
        tch_cflags_name="$tch_cxx_flags_name"
        tch_cflags="$tch_cxx_flags"
        tch_cc_is_clang="$tch_cxx_is_clang"
        tch_cc_version="$tch_cxx_version"
        tch_clang="$tch_cxx_clang"
        tch_lang="c++"
        tch_suffix="CXXFLAGS"
        tch_drv="cxx"
    else
        tch_cc="$tch_c_cc"
        tch_cflags_name="$tch_c_flags_name"
        tch_cflags="$tch_c_flags"
        tch_cc_is_clang="$tch_c_is_clang"
        tch_cc_version="$tch_c_version"
        tch_clang="$tch_c_clang"
        tch_lang="c"
        tch_suffix="CFLAGS"
        tch_drv="c"
    fi
}

# The same for the compiler that links, the C++ one where one is named, with
# an l after tch_, and tch_ldrv, its language.
tch_link_driver() {
    tch_driver_was="$tch_drv"
    if test -n "$tch_cxx_cc"; then
        tch_driver cxx
    else
        tch_driver c
    fi
    tch_lcc="$tch_cc"
    tch_lcflags="$tch_cflags"
    tch_lcc_is_clang="$tch_cc_is_clang"
    tch_lclang="$tch_clang"
    tch_llang="$tch_lang"
    tch_lsuffix="$tch_suffix"
    tch_ldrv="$tch_drv"
    tch_driver "$tch_driver_was"
}

# Run a command, keeping its diagnostics, untranslated, in tch_diagnostics.
tch_capture() {
    printf '%s\n' "$[*]" >&AS_MESSAGE_LOG_FD
    tch_diagnostics="$(LC_ALL=C "$[@]" 2>&1 >/dev/null)"
    tch_status=$?
    test -z "$tch_diagnostics" || printf '%s\n' "$tch_diagnostics" >&AS_MESSAGE_LOG_FD
    return $tch_status
}

# Run the compiler that way, with its Clang target, as the build does, and
# tch_plain last.
tch_cc_exec() {
    tch_capture $tch_cc $tch_clang "$[@]" $tch_plain
}

# The same, with its flags given first, as the build has them.
tch_cc_run() {
    tch_cc_exec $tch_cflags "$[@]"
}

# Print the format of an object, given as its file, going by its first bytes:
# ELF, Mach-O, PE (for COFF), or unknown.
tch_object_format() {
    case "$(od -A n -t x1 -N 4 "$[1]" | tr -d ' \n')" in
        7f454c46) echo ELF ;;
        cffaedfe|cefaedfe|feedfacf|feedface) echo Mach-O ;;
        4c01*|6486*|64aa*|c401*|0000ffff) echo PE ;;
        *) echo unknown ;;
    esac
}

# Print why the command that tch_capture ran last failed: the first line of
# its diagnostics that is no warning or note, nor says where one is, as the
# assembler's heading does, past what collect2 prints for --version, or else
# its exit status.
tch_why_failed() {
    printf '%s\n' "$tch_diagnostics" | $AWK '
        /^collect2 version / { getline; next }
        NF == 0 || /(warning|note):|^[[ \t]]|^In file included from |: ([[Ii]]n|At) .*:$/ { next }
        /(^|: )Assembler messages:$/ { next }
        { print; exit }' | $GREP . || echo "it exited with status $tch_status"
}

# Print an extended regular expression for a flag's name, up to any "=", with
# the dashes after the first optional, as compilers leave the value out or
# spell the flag differently.
tch_flag_name() {
    printf '%s\n' "$[1]" | $SED 's/=.*//; s/^-//; s/-/-?/g; s/^/-/'
}

# Succeed if tch_diagnostics name a flag, which has to stand on its own, as
# "-pie" would otherwise be found in a complaint about "-no-pie".
tch_flag_is_named() {
    tch_named="[[^[:alnum:]]]$(tch_flag_name "$[1]")([[^-[:alnum:]]]|\$)"
    printf '%s\n' "$tch_diagnostics" | $EGREP -q "(error|warning|note):.*$tch_named"
}

# Succeed if the flags given enable LTO, as the last -flto or -fno-lto decides.
tch_enables_lto() {
    tch_lto=1
    for tch_flag in $[*]; do
        case "$tch_flag" in
            -flto|-flto=*) tch_lto=0 ;;
            -fno-lto) tch_lto=1 ;;
        esac
    done
    return $tch_lto
}

# Print why the compiler fails to compile with the flags given, or nothing.
tch_compile_error() {
    tch_cc_run "$[@]" -c -o /dev/null || tch_why_failed
}

# Succeed if the compiler fails to compile the source, the arguments after the
# second, with flags, the first, after compile flags, the second, but not
# without them, or fails otherwise, so that a build that fails anyway stops at
# what fails it first.
tch_breaks_with() {
    tch_breaking="$[1]"
    tch_breaking_cflags="$[2]"
    shift 2
    tch_with="$(tch_compile_error $tch_breaking_cflags $tch_breaking "$[@]")"
    test -n "$tch_with" || return 1
    tch_without="$(tch_compile_error $tch_breaking_cflags "$[@]")"
    test "x$tch_with" != "x$tch_without"
}

# Succeed if flags, the first argument, break compiling with compile flags, the
# second, whatever the diagnostics call them: as the build compiles, then
# without LTO, as what is compiled without it takes the flags too, then
# assembling, as the build may assemble with the flags.
tch_breaks() {
    tch_breaks_with "$[1]" "$[2]" -x $tch_lang /dev/null && return 0
    if tch_enables_lto "$tch_cc $tch_cflags $[2]"; then
        tch_breaks_with "$[1]" "$[2] -fno-lto" -x $tch_lang /dev/null && return 0
    fi
    tch_breaks_with "$[1]" "$[2]" -x assembler-with-cpp /dev/null
}

# Succeed if the compiler takes a flag, the first argument, after compile
# flags, the second: no diagnostic names it, as some compilers only warn of the
# flags that they do not take, and it does not break compiling.
tch_takes_flag() {
    tch_cc_run $[2] $[1] -c -x $tch_lang /dev/null -o /dev/null
    ! tch_flag_is_named "$[1]" && ! tch_breaks "$[1]" "$[2]"
}

# Print linker arguments in the form that the linker takes them, through the
# compiler where it links.
tch_ld_flag() {
    if test -n "$tch_ld"; then
        printf '%s\n' "$[*]"
    else
        printf -- '-Wl'
        for tch_arg; do
            printf ',%s' "$tch_arg"
        done
        printf '\n'
    fi
}

# Print the help of the linker, given the compile flags of the compiler that
# links and the linker flags of what is being checked, as the compiler links
# with both.
tch_ld_help() {
    if test -n "$tch_ld"; then
        LC_ALL=C $tch_ld --help 2>/dev/null
    else
        LC_ALL=C $tch_lcc $tch_lclang $tch_lcflags $[1] $tch_ldflags $[2] -Wl,--help 2>/dev/null
    fi
}

# Succeed if the help of the linker lists a flag, given the compile flags and
# linker flags as tch_ld_help is. Help lines name a flag with one dash or two,
# and may follow it with a comma, an "=", or a "@<:@" for its value.
tch_ld_lists_flag() {
    tch_ld_help "$[2]" "$[3]" | $EGREP -q '(^|[[[:space:]]])-?'"$[1]"'([[[:space:],=@<:@]]|$)'
}

# Print the diagnostics of linking nothing with linker arguments, given after
# the flags that tch_ld_help takes.
tch_ld_link_nothing() {
    tch_link_cflags="$[1]"
    tch_link_ldflags="$[2]"
    shift 2
    if test -n "$tch_ld"; then
        LC_ALL=C $tch_ld $tch_ldflags $tch_link_ldflags "$[@]" -o /dev/null 2>&1 >/dev/null
    else
        LC_ALL=C $tch_lcc $tch_lclang $tch_lcflags $tch_link_cflags $tch_ldflags \
            $tch_link_ldflags $(tch_ld_flag "$[@]") $tch_plain \
            -o /dev/null 2>&1 >/dev/null
    fi
}

# Print the first line of what a command prints for --version.
tch_version_line() {
    LC_ALL=C "$[@]" --version 2>/dev/null </dev/null | $SED 1q
}

# The same for the linker, given the flags that tch_ld_help takes.
tch_ld_banner() {
    if test -n "$tch_ld"; then
        tch_version_line $tch_ld
    else
        LC_ALL=C $tch_lcc $tch_lclang $tch_lcflags $[1] $tch_ldflags $[2] -Wl,--version \
            2>/dev/null </dev/null | $SED 1q
    fi
}

# Print what a command is, and its version, from the first line of its
# --version on standard input: "LD 2.42", "GOLD 2.42", or "GNU 2.42" for GNU
# ld, gold, and the rest of GNU binutils, by the release of binutils, past
# anything in parentheses, where distributions put numbers of their own, "LLD
# 18.1" or "LLVM 18.1" for LLD and the rest of LLVM, "NASM 2.16" for nasm, or
# nothing.
tch_version_of() {
    $SED -n -e '1s/^GNU gold [[^0-9]]*\([[0-9]][[0-9.]]*\).*/GOLD \1/p' \
        -e '1s/^NASM version \([[0-9]][[0-9.]]*\).*/NASM \1/p' \
        -e ':a' -e 's/([[^()]]*)//' -e 'ta' \
        -e '1s/^GNU ld [[^0-9]]*\([[0-9]][[0-9.]]*\).*/LD \1/p' \
        -e '1s/^GNU [[^ ]]* [[^0-9]]*\([[0-9]][[0-9.]]*\).*/GNU \1/p' \
        -e 's/.*LLD \([[0-9]][[0-9.]]*\).*/LLD \1/p' \
        -e 's/.*LLVM version \([[0-9]][[0-9.]]*\).*/LLVM \1/p' \
        -e 's/^OVERVIEW: [[a-z]]* tool$/LLVM 7/p' | $SED 1q
}

# Print the same of a command, given as its words, from its --version, or -v
# or --help, as LLVM 7's objcopy and strip print help alone, and nasm before
# 2.15 knows only -v.
tch_tool_version() {
    { LC_ALL=C "$[@]" --version || LC_ALL=C "$[@]" -v || LC_ALL=C "$[@]" --help; } 2>/dev/null </dev/null |
        tch_version_of
}

# Print the name of what tch_version_of tells, given as its first word, for
# messages, and that of a command of it, given the second word "of", as in
# "objcopy is of GNU binutils 2.42".
tch_tool_kind_name() {
    case "$[1]$[2]" in
        LD*) echo "GNU ld" ;;
        GOLD*) echo "gold of binutils" ;;
        GNUof|LLVMof) echo "of $(tch_tool_kind_name "$[1]")" ;;
        GNU*) echo "GNU binutils" ;;
        NASM*) echo "nasm" ;;
        *) echo "$[1]" ;;
    esac
}

# Stop where a version, the second argument, of what tch_version_of tells, or
# GCC or Clang, the first, is older than the oldest that the checks work with,
# saying what it is, the third.
tch_base_floor() {
    case "$[1]" in
        GCC) tch_base="4.8" ;;
        Clang|LLD|LLVM) tch_base="6" ;;
        *) return 0 ;;
    esac
    AS_VERSION_COMPARE([$[2]], [$tch_base],
        [tch_needed="$(tch_tool_kind_name "$[1]") $tch_base or later"
         AC_MSG_ERROR([$[3], but $tch_needed is required])])
}

# Succeed if the linker with a banner, the second argument, is the one that a
# -fuse-ld flag, the first, asks for. A path can have any name, and ld is LLD
# on some systems, so this goes by the banner of the linker asked for, if it
# runs, and by its name, without any target or version (as in
# aarch64-linux-ld.bfd or ld.lld-18), only if it is not a path. GNU ld calls
# itself ld, not bfd.
tch_runs_fuse_ld() {
    tch_fuse="${1#-fuse-ld=}"
    tch_fuse_banner=""
    case "$tch_fuse" in
        /*|ld) tch_fuse_banner="$(tch_version_line $tch_fuse)" ;;
    esac
    if test -n "$tch_fuse_banner"; then
        test "x$tch_fuse_banner" = "x$[2]" && return 0
        case "$tch_fuse" in
            /*) return 1 ;;
        esac
    fi
    tch_fuse_name="$(printf '%s\n' "$tch_fuse" | $AWK -F- '{
        sub(/.*\//, ""); name = $[1]
        for (i = 1; i <= NF; i++) if ($i == "ld" || $i ~ /^ld\./) { name = $i; break }
        sub(/^ld\./, "", name); print (name == "bfd" ? "ld" : name) }')"
    printf '%s\n' "$[2]" | $EGREP -qi "(^|[[^[:alnum:]]])$tch_fuse_name([[^[:alnum:]]]|\$)"
}

# Print the last -fuse-ld flag among the flags, given as tch_ld_help takes
# them, or nothing, as also where Clang's --ld-path, which wins over any, is
# among them.
tch_picked_ld() {
    tch_picked=""
    for tch_flag in $tch_lcc $tch_lcflags $[1] $tch_ldflags $[2]; do
        case "$tch_flag" in
            -fuse-ld=*) test "x$tch_picked" = "xnone" || tch_picked="$tch_flag" ;;
            --ld-path=*) tch_picked="none" ;;
        esac
    done
    test "x$tch_picked" = "xnone" || printf '%s\n' "$tch_picked"
}

# Set tch_via_driver to yes if Clang, given the flags that tch_ld_help takes,
# hands the link over to another compiler driver, which need not be named
# "gcc", seen by the linker flags being passed on as they are rather than
# translated for a linker, or else to no.
tch_links_via_driver() {
    tch_via_driver="no"
    LC_ALL=C $tch_lcc $tch_lclang $tch_lcflags $[1] $tch_ldflags $[2] \
        -Wl,--version -@%:@@%:@@%:@ 2>&1 </dev/null | $GREP '^ "' | $SED '$!d' |
        $GREP -q -- '-Wl,' && tch_via_driver="yes"
}

# Add to tch_lto_given, starting with a space, the options of LLVM's that LTO
# is given through the linker, where LLD runs LTO, as options of its own where
# the build runs it, or Clang links and hands the linker its plugin, as
# tch_lto_plugin_of says, for the compiler being checked with compile flags,
# the argument, unless given already. They give what Clang leaves out of LTO
# objects where the IR lacks it, as Clang gives it to the compiler that it
# runs: the code model, which versions before 8 leave out, and the ABI, which
# some leave out, with the features of the target, which LLVM 9 ignores
# otherwise.
tch_lto_options() {
    tch_ir="$(LC_ALL=C $tch_cc $tch_clang $tch_cflags $[1] -w -S -emit-llvm -o - \
        -x $tch_lang /dev/null 2>/dev/null)"
    case "$tch_ir" in
        *"; ModuleID"*) ;;
        *) return ;;
    esac
    tch_given="$(LC_ALL=C $tch_cc $tch_clang $tch_cflags $[1] -w -@%:@@%:@@%:@ -c -o /dev/null \
        -x $tch_lang /dev/null 2>&1 | $AWK '/"-cc1"/ {
            for (i = 1; i <= NF; i++) { gsub(/"/, "", $i); a[[i]] = $i }
            for (i = 1; i <= NF; i++) {
                if (a[[i]] ~ /^-mcmodel=/) print "code-model=" substr(a[[i]], 10)
                else if (a[[i]] == "-mcode-model") print "code-model=" a[[i + 1]]
                else if (a[[i]] == "-target-abi") print "target-abi=" a[[i + 1]]
                else if (a[[i]] == "-target-feature") print "mattr=" a[[i + 1]]
            }
        }')"
    tch_model=""
    tch_abi_options=""
    for tch_word in $tch_given; do
        case "$tch_word" in
            code-model=*) tch_model="${tch_word#code-model=}" ;;
        esac
    done
    case "$tch_ir" in
        *'"Code Model"'*) tch_model="" ;;
    esac
    case "$tch_given $tch_ir" in
        *'"target-abi"'*) ;;
        *target-abi=*)
            for tch_word in $tch_given; do
                case "$tch_word" in
                    target-abi=*|mattr=*) tch_abi_options="$tch_abi_options -$tch_word" ;;
                esac
            done ;;
    esac
    # The plugin of Clang 6 leaves out a code model other than its default, so
    # that what then does not fit fails to link, but for gold before 2.27,
    # which truncates it without failing.
    if test "x$tch_lto_plugin" = "xyes" && test -z "$tch_lld_version" &&
        test -n "$tch_model" && test "x$tch_model" != "xsmall"; then
        tch_clang_major="$($tch_lcc -dM -E -x $tch_llang /dev/null 2>/dev/null |
            $SED -n 's/^#define __clang_major__ //p')"
        tch_gold="$(printf '%s\n' "$tch_banner" | tch_version_of |
            $SED -n 's/^GOLD //p')"
        if test "x$tch_clang_major" = "x6" && test -n "$tch_gold"; then
            AS_VERSION_COMPARE([$tch_gold], [2.27],
                [AC_MSG_RESULT([no])
                 AC_MSG_ERROR([LTO with Clang 6 through gold $tch_gold builds for the small code model instead, which gold before 2.27 links wrongly without failing: link with LLD, or build without LTO])])
        fi
    fi
    for tch_option in ${tch_model:+-code-model=$tch_model} $tch_abi_options; do
        if test -n "$tch_lld_version" && test -n "$tch_ld"; then
            tch_lto_option="-mllvm=$tch_option"
        elif test -n "$tch_lld_version"; then
            tch_lto_option="-Wl,-mllvm,$tch_option"
        elif test "x$tch_lto_plugin" = "xyes"; then
            tch_lto_option="-Wl,-plugin-opt=$tch_option"
        else
            continue
        fi
        case " $tch_lto_given " in
            *" $tch_lto_option "*) ;;
            *) tch_lto_given="$tch_lto_given $tch_lto_option" ;;
        esac
    done
}

# Set tch_lto_plugin to yes where the compiler that links is Clang and its
# flags with the compile flags of what is being checked of it and linker flags,
# the arguments, enable LTO, as it then hands the linker its plugin, or else to
# nothing.
tch_lto_plugin_of() {
    tch_lto_plugin=""
    test -z "$tch_ld" && test "x$tch_lcc_is_clang" = "xyes" &&
        tch_enables_lto "$tch_lcc $tch_lcflags $[1] $tch_ldflags $[2]" && tch_lto_plugin="yes"
}

# Set tch_lto_given as tch_lto_options does, for each compiler that is Clang
# and whose flags enable LTO, given the flags of what is being checked of the
# compiler and of the C++ compiler, the first two arguments, and tch_lto_any to
# yes where there is such a compiler, or else to nothing. With a third
# argument, the first such compiler starts a check of what LTO is given.
tch_lto_all() {
    tch_lto_drv_was="$tch_drv"
    tch_lto_given=""
    tch_lto_any=""
    for tch_lto_drv in $tch_drivers; do
        tch_driver $tch_lto_drv
        tch_lto_vflags="$[1]"
        test "x$tch_lto_drv" = "xc" || tch_lto_vflags="$[2]"
        test "x$tch_cc_is_clang" = "xyes" && tch_enables_lto "$tch_cc $tch_cflags $tch_lto_vflags" ||
            continue
        test -z "$[3]" || test -n "$tch_lto_any" ||
            AC_MSG_CHECKING([what LTO is to be given for $tch_name])
        tch_lto_any="yes"
        tch_lto_options "$tch_lto_vflags"
    done
    tch_driver "$tch_lto_drv_was"
}

# Set tch_lto_ldflags to linker flags, the first argument, without what LTO was
# given in them before, the second, and with what tch_lto_given holds that they
# do not, which tch_lto_added is set to.
tch_lto_ldflags() {
    tch_lto_ldflags="$[1]"
    if test -n "$[2]"; then
        tch_lto_ldflags=""
        set -f
        for tch_word in $[1]; do
            case " $[2] " in
                *" $tch_word "*) ;;
                *) tch_lto_ldflags="$tch_lto_ldflags $tch_word" ;;
            esac
        done
        set +f
        tch_lto_ldflags="${tch_lto_ldflags@%:@ }"
    fi
    tch_lto_added=""
    for tch_word in $tch_lto_given; do
        case " $tch_lto_ldflags " in
            *" $tch_word "*) ;;
            *) tch_lto_added="$tch_lto_added $tch_word" ;;
        esac
    done
    tch_lto_ldflags="$tch_lto_ldflags$tch_lto_added"
}

# Succeed if the compiler that links, where it links, takes a flag, the first
# argument, when linking nothing after its compile flags, the second, and
# linker flags, the third: no diagnostic names it, as Clang warns of the flags
# that it ignores, and linking does not fail with it but not without.
tch_links_with_flag() {
    tch_unused=""
    test "x$tch_lcc_is_clang" = "xno" || tch_unused="-Wunused-command-line-argument"
    tch_capture $tch_lcc $tch_lclang $tch_lcflags $[2] $tch_ldflags $[3] $[1] \
        $tch_unused -Wl,--version $tch_plain </dev/null
    tch_link_status=$?
    tch_link_with="$(tch_why_failed)"
    tch_flag_is_named "$[1]" && return 1
    test $tch_link_status = 0 && return 0
    ! tch_capture $tch_lcc $tch_lclang $tch_lcflags $[2] $tch_ldflags $[3] \
        -Wl,--version $tch_plain </dev/null && test "x$(tch_why_failed)" = "x$tch_link_with"
}

# Print flags, the arguments after the first, without those that the first
# says to leave out. For "probe": those that name files, which may not be made
# yet, or be found only through the build's own flags, and those that have the
# compiler write other files, or print more or otherwise. For "test", also
# those that the test program is not built with: those that need a runtime, a
# plugin, or the whole program, move functions, name what only the build has,
# or make the linker stricter. Libraries and objects are left out too. The
# flags are the compiler's, or the linker's where the compiler does not link
# and the first argument ends in "-ld". A flag that takes a value is taken with
# it.
tch_flags_without() {
    tch_without_mode="${1%-ld}"
    tch_without_kind="cc"
    test "x$tch_without_mode" = "x$[1]" || test -z "$tch_ld" || tch_without_kind="ld"
    shift
    printf '%s\n' $[*] | $AWK -v mode="$tch_without_mode" -v kind="$tch_without_kind" '
        function is_ld_value(piece,   name) {
            name = piece
            sub(/^-Wl,--?/, "", name)
            return piece ~ /^-Wl,-/ && piece !~ /=/ && [index](" " ldvalues " ", " " name " ") > 0
        }
        function matches(k,   q, p) {
            for (q = 1; q <= np; q++) {
                p = pat[[q]]
                if (p ~ /%$/) {
                    p = substr(p, 1, length(p) - 1)
                    if (substr(k, 1, length(p)) == p) return 1
                } else if (k == p) {
                    return 1
                }
            }
            return 0
        }
        function add(t, k) {
            n++
            text_of[[n]] = t
            key_of[[n]] = k
        }
        BEGIN {
            words = 0
            n = 0
            passon = " -Xclang -Xlinker -Xassembler -Xpreprocessor -mllvm "
            values = " -MF -MT -MQ -MJ -include -imacros -include-pch -aux-info -T -Ttext " \
                "-Tdata -Tbss -e -l "
            files = "T dT script default-script version-script dynamic-list just-symbols " \
                "Map dependency-file R library reproduce why-extract print-archive-stats " \
                "print-symbol-order print-symbol-counts lto-obj-path"
            ldvalues = files " Ttext Ttext-segment Trodata-segment Tldata-segment Tdata " \
                "Tbss section-start e entry defsym require-defined orphan-handling soname " \
                "h plugin rpath rpath-link dynamic-linker I exclude-libs audit depaudit f " \
                "auxiliary F filter"
            np = split("-M% -include% -imacros% -aux-info% -save-temps% --save-temps% " \
                "-save-stats% --save-stats% -gsplit-dwarf% -fstack-usage " \
                "-fcallgraph-info% -ftest-coverage --coverage -coverage -fdump-% " \
                "-fopt-info% -fsave-optimization-record% -foptimization-record-% " \
                "-ftime-trace% -fdiagnostics-format% -fdiagnostics-add-output% " \
                "-fdiagnostics-set-output% -v --verbose -T% -l% -Wl,-l% -Wl,-v", pat, " ")
            names = files " verbose time-trace save-temps"
            if (mode == "test") {
                m = split("-fsanitize% -fasan-shadow-offset% -finstrument-functions% " \
                    "-fstack-protector% -fstack-limit% -fsplit-stack -fprofile% " \
                    "-fcoverage% -ftrapv -mfunction-return% -mindirect-branch% " \
                    "-msave-restore -pg -mrecord-mcount -mnop-mcount -fplugin% " \
                    "-fpass-plugin% -fwhole-program% -fvirtual-function-elimination " \
                    "-fpatchable-function-entry% -e% -Wl,-e,% -Wl,-fatal-warnings " \
                    "-Wl,--fatal-warnings", more, " ")
                for (i = 1; i <= m; i++) pat[[++np]] = more[[i]]
                names = names " section-start entry defsym require-defined orphan-handling"
            }
            m = split(names, more, " ")
            for (i = 1; i <= m; i++) {
                pat[[++np]] = "-Wl,-" more[[i]] "%"
                pat[[++np]] = "-Wl,--" more[[i]] "%"
            }
        }
        NF > 0 { word[[++words]] = $[0] }
        END {
            for (i = 1; i <= words; i++) {
                w = word[[i]]
                if (kind == "ld") {
                    add(w, "-Wl," w)
                } else if (w ~ /^-Wl,/) {
                    m = split(substr(w, 5), more, ",")
                    for (j = 1; j <= m; j++) {
                        if (more[[j]] != "") add("-Wl," more[[j]], "-Wl," more[[j]])
                    }
                } else if (i < words && [index](passon, " " w " ") > 0) {
                    i++
                    if (w == "-Xlinker") add(w " " word[[i]], "-Wl," word[[i]])
                    else add(w " " word[[i]], w "," word[[i]])
                } else if (i < words && [index](values, " " w " ") > 0) {
                    i++
                    add(w " " word[[i]], w word[[i]])
                } else {
                    add(w, w)
                }
            }
            out = ""
            for (i = 1; i <= n; i++) {
                text = text_of[[i]]
                key = key_of[[i]]
                if (i < n && is_ld_value(key)) {
                    i++
                    text = text " " text_of[[i]]
                    if (key_of[[i]] ~ /^-Wl,/) key = key "," substr(key_of[[i]], 5)
                    else key = key ",," key_of[[i]]
                }
                if (matches(key)) continue
                if (key ~ /\.(a|o|so)$/ && (key !~ /^-/ || key ~ /^-Wl,[[^-]]/)) continue
                out = out (out == "" ? "" : " ") text
            }
            print out
        }
    '
}

# Write the test program that tch_test_link links, in conftest_link.c, which
# the compiler that links compiles, and conftest_part.c and conftest_asm.S,
# which each compiler builds, as TCH_PART_CC or TCH_PART_CXX says, and its
# linker script, conftest.lds, whose assertions fail the link where it goes
# wrong. The script uses only what LLD 6, GNU ld 2.17, and gold 2.24 take, so
# no && or ||, which LLD 6 lacks.
tch_write_test() {
    cat >conftest_link.c <<'TCH_EOF'
#ifdef __cplusplus
extern "C" {
#endif

int tch_entry(void);
int tch_pad_1(int value);
int tch_pad_2(int value);
int tch_pad_3(int value);

/* Functions, but data under LLD, which may assert before it relaxes, which
   moves functions: its map tells where they end up instead. */
#ifdef TCH_LLD
int tch_function_1(int value);
int tch_function_2(int value);
int tch_function_3(int value);

extern int tch_aligned_1, tch_aligned_2, tch_aligned_3;
__attribute__((__aligned__(64))) int tch_aligned_1 = 1;
__attribute__((__aligned__(64))) int tch_aligned_2 = 2;
__attribute__((__aligned__(64))) int tch_aligned_3 = 3;
#else
int tch_function_1(int value) __asm__ ("tch_aligned_1");
int tch_function_2(int value) __asm__ ("tch_aligned_2");
int tch_function_3(int value) __asm__ ("tch_aligned_3");
#endif

/* In conftest_part.c and conftest_asm.S, which each compiler builds. The
   linker script also asks where tch_aligned_c and tch_aligned_cxx end up,
   which stand here for a compiler not named. */
int tch_part_c(int value);
int tch_part_cxx(int value);

extern const char tch_asm_c[[]], tch_asm_cxx[[]];
extern const char tch_aligned_c[[]], tch_aligned_cxx[[]];
#ifndef TCH_PART_CC
__attribute__((__aligned__(64))) const char tch_aligned_c[[]] = { 1 };
#endif
#ifndef TCH_PART_CXX
__attribute__((__aligned__(64))) const char tch_aligned_cxx[[]] = { 1 };
#endif

/* Nothing refers to this, so only KEEP keeps it. */
extern const int tch_kept;
__attribute__((__used__, __section__(".tch_keep"))) const int tch_kept = 1;

/* The linker script sets a symbol to where this goes, but for the padding that
   aligns it, past sections that gold 2.26 sets it after. */
extern const int tch_marked;
__attribute__((__used__, __section__(".tch_marked"))) const int tch_marked = 2;

extern int tch_data;
int tch_data = 5;

/* A PIE has a relative relocation for this, in the form that the flags ask
   for. */
extern int *tch_pointer;
int *tch_pointer = &tch_data;

/* Each pad, of a size of its own, misplaces what follows unless it is aligned,
   which the linker does where code is relaxed, at the start of a section
   (tch_function_1), and within one (tch_function_2 and tch_function_3). */
__attribute__((__noinline__)) int tch_pad_1(int value) {
    return (value << 1) + value + 1;
}

__attribute__((__noinline__, __aligned__(64))) int tch_function_1(int value) {
    return value + 1;
}

__attribute__((__noinline__)) int tch_pad_2(int value) {
    return (value ^ tch_data) + (value & 5);
}

__attribute__((__noinline__, __aligned__(64), __section__(".text.tch_pair")))
int tch_function_2(int value) {
    return value + 2;
}

__attribute__((__noinline__)) int tch_pad_3(int value) {
    return (value << 2) + (value ^ 9) + (value | 3) + tch_data;
}

__attribute__((__noinline__, __aligned__(64), __section__(".text.tch_pair")))
int tch_function_3(int value) {
    return value + 3;
}

int tch_entry(void) {
#ifdef TCH_LLD
    tch_data += tch_aligned_1 + tch_aligned_2 + tch_aligned_3;
#endif
    tch_data += tch_aligned_c[[0]] + tch_aligned_cxx[[0]];
#ifdef TCH_PART_CC
    tch_data += tch_part_c(1) + tch_asm_c[[0]];
#endif
#ifdef TCH_PART_CXX
    tch_data += tch_part_cxx(2) + tch_asm_cxx[[0]];
#endif
    return tch_function_1(tch_data) + tch_pad_1(2) + tch_function_2(3) + tch_pad_2(4)
         + tch_function_3(5) + tch_pad_3(*tch_pointer);
}

#ifdef __cplusplus
}
#endif
TCH_EOF
    cat >conftest_part.c <<'TCH_EOF'
/* The part of the test program that each compiler compiles, with LTO where the
   build uses it, and which the rest calls, and is called by. */
#ifdef __cplusplus
extern "C" {
#endif

#ifdef TCH_PART_CC
#   define TCH_PART tch_part_c
#   define TCH_OFFSET 1
#else
#   define TCH_PART tch_part_cxx
#   define TCH_OFFSET 2
#endif

int tch_pad_1(int value);
int TCH_PART(int value);

/* LLD 9 and newer do not take the debug information that Clang 8 and older
   give a loop once it is inlined. */
static int tch_loop(int value) {
    int result = 0;

    while (value > 0) {
        result = tch_pad_1(result);
        value--;
    }

    return result;
}

/* These share a section, within which compilers that relax code leave it to
   the linker to align the second. */
__attribute__((__noinline__, __aligned__(64), __section__(".text.tch_pair")))
static int tch_pair_1(int value) {
    return value + 1;
}

__attribute__((__noinline__, __aligned__(64), __section__(".text.tch_pair")))
static int tch_pair_2(int value) {
    return value + 2;
}

int TCH_PART(int value) {
    return tch_loop(value) + tch_pair_1(value) + tch_pair_2(value) + TCH_OFFSET;
}

#ifdef __cplusplus
}
#endif
TCH_EOF
    cat >conftest_asm.S <<'TCH_EOF'
/* The part of the test program that each compiler assembles, as some leave
   alignment to linker relaxation only where they assemble. Under LLD, what the
   linker script asks about is data, and the map tells where the code ends
   up. */
#ifdef TCH_PART_CC
#   define TCH_ASM tch_asm_c
#   define TCH_ALIGNED tch_aligned_c
#else
#   define TCH_ASM tch_asm_cxx
#   define TCH_ALIGNED tch_aligned_cxx
#endif

.section .text.tch_asm, "ax"
.globl TCH_ASM
.type TCH_ASM, %function
TCH_ASM:
    nop
.size TCH_ASM, . - TCH_ASM
.balign 64
#ifndef TCH_LLD
.globl TCH_ALIGNED
.type TCH_ALIGNED, %function
TCH_ALIGNED:
    nop
.size TCH_ALIGNED, . - TCH_ALIGNED
#else
.type tch_asm_aligned, %function
tch_asm_aligned:
    nop
.size tch_asm_aligned, . - tch_asm_aligned
#endif

#ifdef TCH_LLD
.section .data.tch_asm, "aw"
.byte 1
.balign 64
.globl TCH_ALIGNED
.type TCH_ALIGNED, %object
TCH_ALIGNED:
.byte 2
.size TCH_ALIGNED, . - TCH_ALIGNED
#endif

.section .note.GNU-stack, "", %progbits
TCH_EOF
    cat >conftest.lds <<'TCH_EOF'
ENTRY(tch_entry)

PHDRS
{
    text PT_LOAD FLAGS(0x05); /* Read, execute */
    rodata PT_LOAD FLAGS(0x04); /* Read */
    data PT_LOAD FLAGS(0x06); /* Read, write */
}

SECTIONS
{
    . = 0x100000;

    .text : {
        *(.text .text.*)
    } :text

    . = ALIGN(0x1000);

    .rodata : {
        *(.rodata .rodata.*)
        tch_mark = .;
        KEEP(*(.tch_marked))
    } :rodata

    .tch_keep : {
        tch_keep_start = .;
        KEEP(*(.tch_keep))
        tch_keep_end = .;
    } :rodata

    .note.gnu.build-id : {
        *(.note.gnu.build-id)
    } :rodata

    /* Old LLDs leave these empty where they are placed, which old objcopies do
       not take. */
    .rela.plt : {
        *(.rela.plt)
    } :rodata

    .rela.dyn : {
        *(.rela.*)
    } :rodata

    .rel.plt : {
        *(.rel.plt)
    } :rodata

    .rel.dyn : {
        *(.rel.*)
    } :rodata

    . = ALIGN(0x1000);

    .data : {
        *(.data .data.*)
        *(.got .got.plt)
    } :data

    .bss : {
        *(.bss .bss.*)
        *(COMMON)
    } :data

    /DISCARD/ : {
        *(.eh_frame*)
        *(.note .note.*)
        *(.comment)
        *(.interp)
    }
}

ASSERT((tch_check_script == 0) + (tch_keep_end - tch_keep_start == 4),
       "it ignores KEEP")
ASSERT((tch_check_script == 0) +
       (tch_marked >= tch_mark) * (tch_marked - tch_mark < 4),
       "it sets symbols where the script does not")
ASSERT((tch_aligned_1 & 63) == 0, "it misaligns functions or data")
ASSERT((tch_aligned_2 & 63) == 0, "it misaligns functions or data")
ASSERT((tch_aligned_3 & 63) == 0, "it misaligns functions or data")
ASSERT((tch_aligned_c & 63) == 0, "it misaligns functions or data")
ASSERT((tch_aligned_cxx & 63) == 0, "it misaligns functions or data")
TCH_EOF
}

# Print the command with which the compiler of a language, c or cxx, compiles
# the test program, in that language, with its compile flags, the second
# argument, as tch_test_link does.
tch_test_compiler() {
    tch_driver "$[1]"
    tch_test_flags="$(tch_flags_without test $tch_cflags $[2])"
    tch_test_lld="${tch_lld_version:+ -DTCH_LLD}"
    printf '%s\n' "$tch_cc $tch_clang $tch_test_flags -w -c$tch_test_lld -x $tch_lang"
}

# Set tch_test_cc_c and tch_test_cc_cxx to the commands that compile the test
# program with the compiler and the C++ compiler, those named, with their
# compile flags, the first and second arguments, and tch_test_ld to the one
# that links it with linker flags, the third, as tch_test_link does, or else
# with the linker script given fourth, a build's own.
tch_test_commands() {
    tch_test_lds="$[4]"
    test -n "$tch_test_lds" || tch_test_lds="conftest.lds"
    tch_test_cc_c=""
    test -z "$tch_c_cc" || tch_test_cc_c="$(tch_test_compiler c "$[1]")"
    tch_test_cc_cxx=""
    test -z "$tch_cxx_cc" || tch_test_cc_cxx="$(tch_test_compiler cxx "$[2]")"
    tch_test_lcflags="$[1]"
    test "x$tch_lsuffix" = "xCFLAGS" || tch_test_lcflags="$[2]"
    if test -n "$tch_ld"; then
        tch_test_ldflags="$(tch_flags_without test-ld $tch_ldflags $[3])"
        tch_test_ld="$tch_ld $tch_test_ldflags -T $tch_test_lds"
        tch_no_undefined="--no-undefined"
    else
        tch_test_ldflags="$(tch_flags_without test $tch_lcflags $tch_test_lcflags \
            $tch_ldflags $[3])"
        tch_test_ld="$tch_lcc $tch_lclang $tch_test_ldflags"
        tch_test_ld="$tch_test_ld -nostdlib -w -Wl,-T,$tch_test_lds"
        tch_no_undefined="-Wl,--no-undefined"
    fi
    test -n "$[4]" ||
        tch_test_ld="$tch_test_ld $(tch_ld_flag --defsym tch_check_script=$tch_check_script)"
}

# Compile a part of the test program with the compiler of a language, c or
# cxx, the first argument, with the command that tch_test_commands set for
# it, and the flags after, and on failure set tch_test_error to COMPILE and
# why, with tch_test_compiler naming the compiler.
tch_test_compile() {
    tch_test_with="$[1]"
    shift
    if test "x$tch_test_with" = "xcxx"; then
        tch_test_compiler="$tch_cxx_cc"
        tch_capture $tch_test_cc_cxx "$[@]" && return
    else
        tch_test_compiler="$tch_c_cc"
        tch_capture $tch_test_cc_c "$[@]" && return
    fi
    tch_test_error="COMPILE $(tch_why_failed)"
    return 1
}

# The macro that names the part of the test program of a language, c or cxx.
tch_test_part() {
    if test "x$[1]" = "xcxx"; then
        echo -DTCH_PART_CXX
    else
        echo -DTCH_PART_CC
    fi
}

# Link the test program, with the parts that the arguments after the first
# two name: c for those of the compiler, compiled without LTO, cxx for those of
# the C++ compiler, and c-lto or cxx-lto for those with LTO, into the file
# given first, with the linker flags given second added.
tch_test_link_to() {
    tch_test_output="$[1]"
    tch_test_added="$[2]"
    shift 2
    tch_test_objects=""
    for tch_test_piece; do
        tch_test_objects="$tch_test_objects conftest_part_$tch_test_piece.o"
        tch_test_objects="$tch_test_objects conftest_asm_${tch_test_piece%-lto}.o"
    done
    tch_capture $tch_test_ld $tch_test_added conftest_link.o $tch_test_objects \
        -o "$tch_test_output"
}

# Succeed if the compiler being checked assembles the part of the test program
# in conftest_asm.S with flags, the first argument, added to compile flags, the
# second.
tch_assembles() {
    if test "x$tch_drv" = "xcxx"; then
        tch_test_cc_cxx="$(tch_test_compiler cxx "$[2] $[1]")"
    else
        tch_test_cc_c="$(tch_test_compiler c "$[2] $[1]")"
    fi
    tch_test_compile "$tch_drv" $(tch_test_part "$tch_drv") \
        -x assembler-with-cpp conftest_asm.S -o conftest_asm.o
}

# Set tch_test_error to why the last link failed: WRONG where a diagnostic
# matches an extended regular expression, as an assertion of the linker script
# that fails gives one, or else LINK.
tch_link_error() {
    tch_wrong="$(printf '%s\n' "$tch_diagnostics" | $EGREP "$[1]" | $SED 1q)"
    if test -n "$tch_wrong"; then
        tch_test_error="WRONG $tch_wrong"
    else
        tch_test_error="LINK $(tch_why_failed)"
    fi
}

# Compile the sources, the arguments after the first five, with the compiler
# being checked, and link them with a linker script, the fourth, with the
# compile flags of the compiler and of the C++ compiler, the first two, and
# linker flags, the third, for TCH_TEST_RESULT to tell how that went. The fifth
# is an extended regular expression for what the assertions of the script say.
tch_test_script() {
    tch_test_with="$tch_drv"
    tch_test_commands "$[1]" "$[2]" "$[3]" "$[4]"
    tch_test_wrong="$[5]"
    shift 5
    tch_test_error=""
    tch_test_objects=""
    for tch_test_source; do
        tch_test_compile "$tch_test_with" -fno-lto "$tch_test_source" \
            -o "${tch_test_source%.c}.o" || return
        tch_test_objects="$tch_test_objects ${tch_test_source%.c}.o"
    done
    tch_capture $tch_test_ld $tch_test_objects -o conftest_in ||
        tch_link_error "$tch_test_wrong"
}

# Link the test program with the compile flags of the compiler and of the C++
# compiler, the first two arguments, and linker flags, the third, run the
# commands that tch_tools names on it, then link it again with conftest_part.c
# compiled with LTO by the compilers whose flags enable it, if any, and if that
# fails, without. Set tch_test_error to COMPILE, LINK, WRONG (linked wrongly),
# the variable of a command that fails, or LTO (links only without it), and
# why, or else to nothing, or to SKIP where what is built is not ELF, as the
# test program is. The linker script's assertions fail a wrong link but for
# unknown relocations, which some linkers only mention, so any mention counts,
# as does a link that writes nothing, and LLD's map tells where functions end
# up. The rest calls conftest_part.c, and no symbol may be left undefined, so
# that the link fails where the linker leaves out what LTO compiles. gold takes
# an LTO object that no plugin of its reads for a linker script, which the
# reason says.
tch_test_link() {
    tch_test_error="SKIP"
    test "x$tch_links_elf" = "xyes" || return 0
    tch_test_commands "$[1]" "$[2]" "$[3]"
    tch_test_error=""
    tch_test_parts=""
    tch_test_lto_parts=""
    tch_test_lto=""
    tch_test_with="c"
    test "x$tch_lsuffix" = "xCFLAGS" || tch_test_with="cxx"
    tch_test_compile "$tch_test_with" -fno-lto $(for tch_test_drv in $tch_drivers; do
            tch_test_part $tch_test_drv; done) conftest_link.c -o conftest_link.o || return
    for tch_test_drv in $tch_drivers; do
        tch_test_compile $tch_test_drv -fno-lto $(tch_test_part $tch_test_drv) \
            conftest_part.c -o conftest_part_$tch_test_drv.o &&
            tch_test_compile $tch_test_drv $(tch_test_part $tch_test_drv) \
            -x assembler-with-cpp conftest_asm.S -o conftest_asm_$tch_test_drv.o || return
        tch_test_parts="$tch_test_parts $tch_test_drv"
        if test "x$tch_test_drv" = "xcxx"; then
            tch_test_drv_cc="$tch_test_cc_cxx"
        else
            tch_test_drv_cc="$tch_test_cc_c"
        fi
        if tch_enables_lto "$tch_test_drv_cc"; then
            tch_test_lto_parts="$tch_test_lto_parts $tch_test_drv-lto"
            tch_test_lto="yes"
        else
            tch_test_lto_parts="$tch_test_lto_parts $tch_test_drv"
        fi
    done
    tch_map=""
    test -z "$tch_lld_version" || tch_map="$(tch_ld_flag -Map conftest.map)"
    tch_test_link_to conftest_in "$tch_map" $tch_test_parts || {
        tch_link_error 'it (ignores KEEP|misaligns functions or data|sets symbols where)'
        return
    }
    tch_wrong="$(printf '%s\n' "$tch_diagnostics" |
        $EGREP '(^|[[[:space:]]])relocation' | $SED 1q)"
    test -z "$tch_wrong" || { tch_test_error="WRONG $tch_wrong"; return; }
    test -s conftest_in || { tch_test_error="WRONG it writes nothing"; return; }
    # Under LLD, the map tells where functions end up.
    if test -n "$tch_lld_version" &&
        $AWK '$NF ~ /^tch_(function_[[123]]|pair_[[12]]|asm_aligned)$/ {
            a = "0" tolower($[1])
            h = "0123456789abcdef"
            if (([index](h, substr(a, length(a) - 1, 1)) - 1) % 4 ||
                [index](h, substr(a, length(a), 1)) != 1)
                bad = 1
        }
        END { exit !bad }' conftest.map; then
        tch_test_error="WRONG it misaligns functions or data"
        return
    fi
    for tch_tool in $tch_tools; do
        eval "tch_tool_command=\"\$$tch_tool\""
        test -n "$tch_tool_command" || continue
        case "$tch_tool" in
            NM*|SIZE*) tch_tool_args="conftest_in" ;;
            OBJCOPY*) tch_tool_args="-O binary conftest_in conftest_out" ;;
            OBJDUMP*) tch_tool_args="-d conftest_in" ;;
            READELF*) tch_tool_args="-a conftest_in" ;;
            # A copy is stripped in place, as llvm-strip 10 takes no -o.
            STRIP*) cp conftest_in conftest_out; tch_tool_args="conftest_out" ;;
            *) continue ;;
        esac
        tch_capture $tch_tool_command $tch_tool_args && continue
        tch_test_error="$tch_tool $(tch_why_failed)"
        return
    done
    test -n "$tch_test_lto" || return 0
    for tch_test_drv in $tch_drivers; do
        case " $tch_test_lto_parts " in
            *" $tch_test_drv-lto "*)
                tch_test_compile $tch_test_drv $(tch_test_part $tch_test_drv) conftest_part.c \
                    -o conftest_part_$tch_test_drv-lto.o || return
                ;;
        esac
    done
    tch_test_link_to conftest_out "$tch_no_undefined" $tch_test_lto_parts && return
    # gold reads an LTO object that no plugin of its reads as a linker script.
    tch_script="no plugin reads this LTO object, so it was read as a linker script"
    tch_why="$(tch_why_failed |
        $SED "s/\(conftest_part_[[a-z]]*-lto\.o\):[[0-9]][[0-9]]*:[[0-9]][[0-9]]*: .*/\1: \
$tch_script/")"
    if tch_test_link_to conftest_out "$tch_no_undefined" $tch_test_parts; then
        tch_test_error="LTO $tch_why"
    else
        tch_test_error="LINK $tch_why"
    fi
}

# Where the test program links wrongly or not at all, as some linkers do with
# code left to linker relaxation to align, set tch_retry_c and tch_retry_cxx
# to the failed-link retry flags in tch_retry_flags that the compiler and the
# C++ compiler, those named, take, and tch_test_error to how the program links
# with them added to their compile flags, the first and second arguments, and
# linker flags, the third, or fail where one of them takes none. Each is given
# the first that it takes, and if the program still does not link, all of them
# that it takes. Compiling with LTO does not assemble, so what a compiler takes
# is seen by assembling: a -Wa, flag where the compiler assembles with it, and
# any other where it also takes it.
tch_retry() {
    tch_retry_c=""
    tch_retry_cxx=""
    tch_retry_all_c=""
    tch_retry_all_cxx=""
    tch_retry_drv_was="$tch_drv"
    for tch_retry_drv in $tch_drivers; do
        tch_retry_cflags="$[1]"
        test "x$tch_retry_drv" = "xc" || tch_retry_cflags="$[2]"
        tch_driver $tch_retry_drv
        tch_retry_taken=""
        for tch_retry_flag in $tch_retry_flags; do
            case "$tch_retry_flag" in
                -Wa,*) ;;
                *) tch_takes_flag "$tch_retry_flag" "$tch_retry_cflags" || continue ;;
            esac
            tch_assembles "$tch_retry_flag" "$tch_retry_cflags" &&
                tch_retry_taken="$tch_retry_taken $tch_retry_flag"
        done
        tch_retry_taken="${tch_retry_taken# }"
        test -n "$tch_retry_taken" || { tch_driver "$tch_retry_drv_was"; return 1; }
        eval "tch_retry_$tch_retry_drv=\"\${tch_retry_taken%% *}\""
        tch_assembles "$tch_retry_taken" "$tch_retry_cflags" &&
            eval "tch_retry_all_$tch_retry_drv=\"\$tch_retry_taken\""
    done
    tch_driver "$tch_retry_drv_was"
    tch_retry_link "$[1] $tch_retry_c" "$[2] $tch_retry_cxx" "$[3]"
    case "$tch_test_error" in
        COMPILE*|LINK*) ;;
        *) return 0 ;;
    esac
    test "x${tch_retry_all_c:-$tch_retry_c}/${tch_retry_all_cxx:-$tch_retry_cxx}" != \
        "x$tch_retry_c/$tch_retry_cxx" || return 0
    tch_retry_c="${tch_retry_all_c:-$tch_retry_c}"
    tch_retry_cxx="${tch_retry_all_cxx:-$tch_retry_cxx}"
    tch_retry_link "$[1] $tch_retry_c" "$[2] $tch_retry_cxx" "$[3]"
}

# Link the test program as tch_test_link does, with compile flags, the first
# two arguments, and linker flags, the third, where TCH_TEST_LINK has
# tch_lto_track set, with what LTO is given replaced as those compile flags
# give it, and set tch_retry_ldflags to the linker flags that it links with.
tch_retry_link() {
    tch_retry_ldflags="$[3]"
    if test -n "$tch_lto_track"; then
        tch_lto_all "$[1]" "$[2]"
        tch_lto_ldflags "$[3]" "$tch_lto_now"
        tch_retry_ldflags="$tch_lto_ldflags"
    fi
    tch_test_link "$[1]" "$[2]" "$tch_retry_ldflags"
}

# Some flags would have the checks fail or leave files behind.
tch_c_flags="$(tch_flags_without probe $tch_c_flags)"
tch_cxx_flags="$(tch_flags_without probe $tch_cxx_flags)"
tch_ldflags="$(tch_flags_without probe-ld $tch_ldflags)"

# Flags undoing what in the compilers and the flags given would keep a flag
# from being found in the diagnostics, which give its name and what is wrong
# with it on one line, without colours.
tch_plain=""
case " $tch_c_cc $tch_c_flags $tch_cxx_cc $tch_cxx_flags $tch_ldflags " in
    *" -fdiagnostics-color "*|*" -fdiagnostics-color="*)
        tch_plain="-fdiagnostics-color=never"
        ;;
esac
case " $tch_c_cc $tch_c_flags $tch_cxx_cc $tch_cxx_flags $tch_ldflags " in
    *" -fmessage-length="*) tch_plain="$tch_plain -fmessage-length=0" ;;
esac

# The languages that compilers are named for, and the compiler that links.
tch_drivers=""
test -z "$tch_c_cc" || tch_drivers="c"
test -z "$tch_cxx_cc" || tch_drivers="$tch_drivers cxx"
AS_IF([test -z "$tch_drivers"], [AC_MSG_ERROR([TCH_@&t@TOOLCHAIN names no compiler])])

# The compilers have to be GCC or Clang, as the checks cannot vouch for others,
# and no older than the oldest that the checks work with, by the macros that
# they define, taken without the flags, which they may be too old for.
for tch_version_drv in $tch_drivers; do
    tch_driver $tch_version_drv
    tch_compiler="GCC"
    tch_macros="__GNUC__ __GNUC_MINOR__"
    AS_IF([test "x$tch_cc_is_clang" = "xyes"],
        [tch_compiler="Clang"
         tch_macros="__clang_major__ __clang_minor__"])
    AC_MSG_CHECKING([for the version of $tch_cc])
    AS_IF([tch_capture $tch_cc -dM -E -x $tch_lang /dev/null], [],
        [AC_MSG_RESULT([unknown])
         tch_why="$(tch_why_failed)"
         AC_MSG_ERROR([$tch_cc does not work: $tch_why])])
    tch_version="$($tch_cc -dM -E -x $tch_lang /dev/null 2>/dev/null |
        $AWK -v macros="$tch_macros" '
            BEGIN { split(macros, name, " ") }
            $[2] == name[[1]] { major = $[3] }
            $[2] == name[[2]] { minor = $[3] }
            END { if (major != "") print major "." minor }')"
    AS_IF([test -n "$tch_version"],
        [AC_MSG_RESULT([$tch_compiler $tch_version])],
        [AC_MSG_RESULT([unknown])
         AC_MSG_ERROR([$tch_cc is neither GCC nor Clang])])
    tch_base_floor "$tch_compiler" "$tch_version" "$tch_cc is $tch_compiler $tch_version"
    eval "tch_${tch_version_drv}_version=\"\$tch_version\""
done

# The LLVM commands that the build runs on what is linked, no older than the
# oldest that the checks work with.
for tch_tool in $tch_tools; do
    eval "tch_tool_command=\"\$$tch_tool\""
    test -n "$tch_tool_command" || continue
    tch_tool_is="$(tch_tool_version $tch_tool_command)"
    test -z "$tch_tool_is" ||
        tch_base_floor "${tch_tool_is%% *}" "${tch_tool_is@%:@* }" \
            "$tch_tool_command is $(tch_tool_kind_name "${tch_tool_is%% *}" of) ${tch_tool_is@%:@* }"
done
tch_driver ${tch_drivers%% *}
tch_link_driver
])

# TCH_FLAGS(VAR, what is built, architecture, [Clang triple], architecture
#           macro, architecture flags, C flags, linker flags, checks,
#           [C++ flags])
# Sets <VAR>_CFLAGS and <VAR>_LDFLAGS for what is built, and <VAR>_CXXFLAGS
# where TCH_TOOLCHAIN names a C++ compiler, placing the C and C++ flags given
# after the Clang target and before its own, and the linker flags given before
# its own linker flags. The checks see all the flags so far, placed as in the
# build. Each compiler named is first checked to work with them, as the checks
# would otherwise blame a missing feature, to define the architecture macro,
# given as its name, with its value where that matters (e.g. "__riscv_xlen
# 64"), unless it is empty, and to emit objects of the format that
# TCH_TOOLCHAIN names, if it names one. The architecture is its name for
# messages, and the Clang triple what Clang is given (e.g.
# x86_64-unknown-none-elf), or nothing for its own. The architecture flags are
# those of the C and C++ flags that pick the architecture (e.g. -m32, with
# which x86-64 compilers build for i686).
AC_DEFUN([TCH_FLAGS], [
    tch_name="$2"
    tch_arch="$3"
    tch_check_script=0
    tch_c_clang=""
    tch_cxx_clang=""
    AS_IF([test "x$tch_c_is_clang" = "xyes" && test -n "$4"],
        [tch_c_clang="-target $4"])
    AS_IF([test "x$tch_cxx_is_clang" = "xyes" && test -n "$4"],
        [tch_cxx_clang="-target $4"])
    tch_link_driver
    $1_CFLAGS="$7"
    $1_CXXFLAGS="_TCH_ARG10($@)"
    $1_LDFLAGS="$8"
    for tch_flags_drv in $tch_drivers; do
        tch_driver $tch_flags_drv
        eval "tch_vflags=\"\$$1_$tch_suffix\""
        tch_flags_error=""
        tch_working_cflags="$tch_cflags $tch_vflags"
        AC_MSG_CHECKING([whether $tch_cc works for $2])
        AS_IF([tch_cc_run $tch_vflags -c -x $tch_lang /dev/null -o /dev/null],
            [AC_MSG_RESULT([yes])],
            [AC_MSG_RESULT([no])
             tch_flags_error="$(tch_why_failed)"
             # Tell whether the compiler or the flags given are at fault,
             # rather than the flags of what is built.
             AS_IF([tch_cc_exec -c -x $tch_lang /dev/null -o /dev/null], [],
                 [tch_error="$(tch_why_failed)"
                  AS_IF([test -n "$tch_clang"],
                      [AC_MSG_ERROR([$tch_cc cannot compile for $4: $tch_error])],
                      [AC_MSG_ERROR([$tch_cc does not work: $tch_error])])])
             AS_IF([tch_cc_run -c -x $tch_lang /dev/null -o /dev/null], [],
                 [tch_error="$(tch_why_failed)"
                  AC_MSG_ERROR([$tch_cc does not work with the given $tch_cflags_name: $tch_error])])
             tch_working_cflags="$tch_cflags"
             # Keep the architecture flags, alone where the flags given clash
             # with them, as -mcmodel=medium does with -m32.
             m4_ifnblank([$6],
                 [tch_working_cflags="$tch_cflags $6"
                  AS_IF([tch_cc_exec $tch_working_cflags -c -x $tch_lang /dev/null -o /dev/null],
                      [], [tch_working_cflags="$6"])])])
        # Checked with the flags that work, as some pick the architecture.
        AS_IF([test -n "$5"], [
            AC_MSG_CHECKING([whether $tch_cc targets $3 for $2])
            AS_IF([$tch_cc $tch_clang $tch_working_cflags -dM -E -x $tch_lang /dev/null \
                   2>/dev/null | $EGREP -q "^.define $5( |\$)"],
                [AC_MSG_RESULT([yes])],
                [AC_MSG_RESULT([no])
                 tch_hint=""
                 AS_IF([test "x$tch_cc_is_clang" = "xno" && test -n "$tch_wrong_hint"],
                     [eval "tch_hint=\": $tch_wrong_hint\""])
                 tch_machine="$($tch_cc $tch_clang $tch_cflags -dumpmachine 2>/dev/null)"
                 AS_IF([test -n "$tch_machine"],
                     [AC_MSG_ERROR([$tch_cc targets $tch_machine and not $3$tch_hint])],
                     [AC_MSG_ERROR([$tch_cc does not target $3$tch_hint])])])
        ])
        AS_IF([test -n "$tch_flags_error"],
            [AC_MSG_ERROR([$tch_cc does not take the flags $2 is built with: $tch_flags_error])])
        # Go by an object that the compiler writes, as Clang before 17 does not
        # define __ELF__ for all ELF targets, and say why where it writes none,
        # as one compiles for LTO without the code generator of the target.
        tch_object=""
        tch_object_why=""
        AS_IF([tch_cc_run $tch_vflags -fno-lto -c -x $tch_lang /dev/null -o conftest_format.o],
            [tch_object="$(tch_object_format conftest_format.o)"],
            [tch_object_why="$(tch_why_failed)"])
        AS_IF([test -n "$tch_format"], [
            AC_MSG_CHECKING([whether $tch_cc emits $tch_format objects for $2])
            AS_IF([test "x$tch_object" = "x$tch_format"],
                [AC_MSG_RESULT([yes])],
                [AC_MSG_RESULT([no])
                 AS_CASE([$tch_object],
                     [""], [AC_MSG_ERROR([$tch_cc cannot compile without LTO for $2: $tch_object_why])],
                     [unknown], [AC_MSG_ERROR([$tch_cc does not emit $tch_format objects for $2])],
                     [AC_MSG_ERROR([$tch_cc emits $tch_object objects for $2, not $tch_format ones])])])
        ])
        # The test program of TCH_TEST_LINK is an ELF one, and the linker
        # checks are about how GNU ld, gold, and LLD link ELF objects.
        AS_IF([test "x$tch_suffix" = "x$tch_lsuffix"], [
            tch_links_elf="no"
            test "x$tch_object" != "xELF" || tch_links_elf="yes"
        ])
    done
    # Have Clang link with the linker that TCH_TOOLCHAIN names, where the
    # compiler links and the flags pick none. Compiler flags are linked with
    # too, for LTO, so keep Clang from warning of those that go unused.
    AS_IF([test "x$tch_lcc_is_clang" = "xyes" && test -z "$tch_ld"], [
        eval "tch_lvflags=\"\$$1_$tch_lsuffix\""
        tch_picks_ld=""
        for tch_flag in $tch_lcc $tch_lcflags $tch_lvflags $tch_ldflags $$1_LDFLAGS; do
            AS_CASE([$tch_flag], [-fuse-ld=*|--ld-path=*], [tch_picks_ld="yes"])
        done
        AS_IF([test -z "$tch_picks_ld" && test -n "$tch_clang_ld"],
            [$1_LDFLAGS="-fuse-ld=$tch_clang_ld $$1_LDFLAGS"])
        $1_LDFLAGS="$$1_LDFLAGS -Wno-unused-command-line-argument"
    ])
    tch_driver ${tch_drivers%% *}
    $9
    AS_IF([test -n "$tch_c_cc"],
        [$1_CFLAGS="${tch_c_clang:+$tch_c_clang }\$($tch_c_flags_name) $$1_CFLAGS"])
    AS_IF([test -n "$tch_cxx_cc"],
        [$1_CXXFLAGS="${tch_cxx_clang:+$tch_cxx_clang }\$($tch_cxx_flags_name) $$1_CXXFLAGS"])
    $1_LDFLAGS="\$($tch_ldflags_name) $$1_LDFLAGS"
    AC_SUBST([$1_CFLAGS])
    AC_SUBST([$1_CXXFLAGS])
    AC_SUBST([$1_LDFLAGS])
])

# _TCH_LANG_DRIVER
# Makes the compiler of the language that AC_LANG has the one that the checks
# run, stopping where TCH_TOOLCHAIN names none of that language.
m4_define([_TCH_LANG_DRIVER], [AC_LANG_CASE([C++],
    [AS_IF([test -n "$tch_cxx_cc"], [tch_driver cxx],
        [AC_MSG_ERROR([TCH_@&t@TOOLCHAIN names no C++ compiler])])],
    [AS_IF([test -n "$tch_c_cc"], [tch_driver c],
        [AC_MSG_ERROR([TCH_@&t@TOOLCHAIN names no C compiler])])])])

# _TCH_LANG_FLAGS(VAR)
# The flags of what is built for the language that AC_LANG has.
m4_define([_TCH_LANG_FLAGS], [AC_LANG_CASE([C++], [$1_CXXFLAGS], [$1_CFLAGS])])

# _TCH_LINK_FLAGS(VAR)
# Sets tch_lvflags to the flags of what is built of the compiler that links.
m4_define([_TCH_LINK_FLAGS], [eval "tch_lvflags=\"\$$1_$tch_lsuffix\""])

# TCH_DRIVER_COMPILES_SOURCE(VAR, what it says, source, error)
# Checks that the compiler compiles a source, given as its text, with the flags
# so far, for checks of a project's own, such as that -malign-double aligns
# 64-bit types to 8 bytes, which Clang before 9 takes and ignores, and stops
# with the error otherwise. The checking line asks "whether <the compiler>
# <what it says> for <what is built>". The source has no "'" in it.
AC_DEFUN([TCH_DRIVER_COMPILES_SOURCE], [
    _TCH_LANG_DRIVER
    AC_MSG_CHECKING([whether $tch_cc $2 for $tch_name])
    AS_IF([printf '%s\n' '$3' | tch_cc_run $_TCH_LANG_FLAGS([$1]) -c -x $tch_lang - -o /dev/null],
        [AC_MSG_RESULT([yes])],
        [AC_MSG_RESULT([no])
         AC_MSG_ERROR([$4])])
])

# TCH_DRIVER_ELF_FLAGS(VAR, what it says, pattern, error)
# Checks that the flags in the ELF header of an object that the compiler makes
# of an empty source with the flags so far, in hexadecimal (e.g. 0x00000041),
# match a shell pattern, for checks of a project's own, such as that the soft
# float ABI that -mabi=lp64s asks for is recorded, as Clang 16 does not, and
# stops with the error otherwise, as TCH_DRIVER_COMPILES_SOURCE does. LTO would
# write bitcode instead, and od without -v may write "*" for a line like the
# one before.
AC_DEFUN([TCH_DRIVER_ELF_FLAGS], [
    _TCH_LANG_DRIVER
    AC_MSG_CHECKING([whether $tch_cc $2 for $tch_name])
    tch_elf_flags=""
    AS_IF([tch_cc_run $_TCH_LANG_FLAGS([$1]) -fno-lto -c -x $tch_lang /dev/null -o conftest.o],
        [tch_elf_flags="$(od -v -A n -t x1 -N 52 conftest.o | $AWK '
            { for (i = 1; i <= NF; i++) b[[n++]] = $i }
            END {
                if (n < 52 || b[[0]] != "7f" || b[[1]] != "45") exit
                o = b[[4]] == "01" ? 36 : 48
                if (b[[5]] == "02") print "0x" b[[o]] b[[o + 1]] b[[o + 2]] b[[o + 3]]
                else print "0x" b[[o + 3]] b[[o + 2]] b[[o + 1]] b[[o]]
            }')"])
    AS_CASE([$tch_elf_flags],
        [$3], [AC_MSG_RESULT([yes])],
        [AC_MSG_RESULT([no])
         AC_MSG_ERROR([$4])])
])

# TCH_DRIVER_FIRST_ACCEPTED_COMPILE_FLAG(VAR, flags)
# Adds to <VAR>_CFLAGS, or <VAR>_CXXFLAGS for C++, the first of flags, each a
# spelling of the same, that the compiler takes, as TCH_DRIVER_HAS_COMPILE_FLAG
# says (e.g. of -mcmodel=medlow -mcmodel=small, as older Clangs spell the
# first).
AC_DEFUN([TCH_DRIVER_FIRST_ACCEPTED_COMPILE_FLAG], [
    _TCH_LANG_DRIVER
    for tch_first_flag in $2; do
        AC_MSG_CHECKING([whether $tch_cc accepts $tch_first_flag for $tch_name])
        AS_IF([tch_takes_flag "$tch_first_flag" "$_TCH_LANG_FLAGS([$1])"],
            [AC_MSG_RESULT([yes])
             _TCH_LANG_FLAGS([$1])="$_TCH_LANG_FLAGS([$1]) $tch_first_flag"
             break],
            [AC_MSG_RESULT([no])])
    done
])

# TCH_DRIVER_HAS_COMPILE_FLAG(VAR, flag, [action if not taken])
# Adds a flag to <VAR>_CFLAGS, or <VAR>_CXXFLAGS for C++, if the compiler takes
# it, as tch_takes_flag says.
AC_DEFUN([TCH_DRIVER_HAS_COMPILE_FLAG], [
    _TCH_LANG_DRIVER
    AC_MSG_CHECKING([whether $tch_cc accepts $2 for $tch_name])
    AS_IF([tch_takes_flag '$2' "$_TCH_LANG_FLAGS([$1])"],
        [AC_MSG_RESULT([yes])
         _TCH_LANG_FLAGS([$1])="$_TCH_LANG_FLAGS([$1]) $2"],
        [AC_MSG_RESULT([no])
         $3])
])

# TCH_DRIVER_COMPILES_WITH(VAR, flags, [action if not taken])
# Adds flags to <VAR>_CFLAGS, or <VAR>_CXXFLAGS for C++, if the compiler
# compiles with them, and they do not break compiling otherwise, as tch_breaks
# says, for flags that compilers do not always name when they reject them.
AC_DEFUN([TCH_DRIVER_COMPILES_WITH], [
    _TCH_LANG_DRIVER
    AC_MSG_CHECKING([whether $tch_cc accepts $2 for $tch_name])
    AS_IF([tch_cc_run $_TCH_LANG_FLAGS([$1]) $2 -c -x $tch_lang /dev/null -o /dev/null &&
           ! tch_breaks '$2' "$_TCH_LANG_FLAGS([$1])"],
        [AC_MSG_RESULT([yes])
         _TCH_LANG_FLAGS([$1])="$_TCH_LANG_FLAGS([$1]) $2"],
        [AC_MSG_RESULT([no])
         $3])
])

# TCH_LINKER(VAR, [minimum LLD version], [minimum GNU ld version],
#            [minimum gold version])
# Checks that the linker is GNU ld, gold, or LLD, by its banner, where what is
# built is ELF, as the build relies on how these link ELF objects, and that it
# is no older than any minimum given for it, GNU ld and gold by the release of
# binutils, which "none" refuses outright. Where a compiler links, it also
# checks that the linker that runs is the one that -fuse-ld asks for, as some
# compilers ignore it on some targets, and has Clang link as for Linux on the
# same architecture, where it runs the linker itself, without that target's
# configuration files, where it hands the link over to another compiler driver,
# as it does on some targets, or runs another linker, as Clang 10 and older do
# for RISC-V. Where the flags of a Clang enable LTO, it gives LTO what Clang
# leaves out of LTO objects. A linker that prints no banner is left to
# TCH_TEST_LINK.
AC_DEFUN([TCH_LINKER], [
    _TCH_LINK_FLAGS([$1])
    AS_IF([test -z "$tch_ld" && test "x$tch_lcc_is_clang" = "xyes"], [
        tch_links_via_driver "$tch_lvflags" "$$1_LDFLAGS"
        tch_fuse_ld="$(tch_picked_ld "$tch_lvflags" "$$1_LDFLAGS")"
        tch_banner="$(tch_ld_banner "$tch_lvflags" "$$1_LDFLAGS")"
        AS_IF([test "x$tch_via_driver" = "xyes" ||
               { test -n "$tch_fuse_ld" &&
                 ! tch_runs_fuse_ld "$tch_fuse_ld" "$tch_banner"; }], [
            tch_linux="$($tch_lcc $tch_lclang -dumpmachine 2>/dev/null | $SED 's/-.*//')-linux-gnu"
            AC_MSG_CHECKING([whether $tch_lcc links itself as for $tch_linux for $tch_name])
            $1_LDFLAGS="$$1_LDFLAGS -target $tch_linux"
            tch_linker_drv="$tch_drv"
            tch_driver $tch_ldrv
            AS_IF([tch_takes_flag --no-default-config "$tch_lvflags"],
                [$1_LDFLAGS="$$1_LDFLAGS --no-default-config"])
            tch_driver "$tch_linker_drv"
            tch_links_via_driver "$tch_lvflags" "$$1_LDFLAGS"
            AS_IF([test "x$tch_via_driver" = "xyes"],
                [AC_MSG_RESULT([no])
                 AC_MSG_ERROR([$tch_lcc still hands the link over to another compiler driver])],
                [AC_MSG_RESULT([yes])])
        ])
    ])
    AC_MSG_CHECKING([for the linker of $tch_name])
    tch_banner="$(tch_ld_banner "$tch_lvflags" "$$1_LDFLAGS")"
    AC_MSG_RESULT([${tch_banner:-unknown}])
    AS_CASE([$tch_links_elf:$tch_banner],
        [no:*|*:|*:"GNU ld "*|*:"GNU gold "*|*:*"LLD "*], [],
        [AC_MSG_ERROR([$tch_ld_name is not GNU ld, gold, or LLD, but $tch_banner])])
    tch_ld_is="$(printf '%s\n' "$tch_banner" | tch_version_of)"
    tch_ld_kind="${tch_ld_is%% *}"
    tch_ld_version="${tch_ld_is#* }"
    AS_CASE([$tch_ld_kind],
        [LLD], [tch_ld_minimum="$2"],
        [LD], [tch_ld_minimum="$3"],
        [GOLD], [tch_ld_minimum="$4"],
        [tch_ld_minimum=""])
    tch_lld_version=""
    test "x$tch_ld_kind" != "xLLD" || tch_lld_version="$tch_ld_version"
    tch_ld_kind_name="$(tch_tool_kind_name "$tch_ld_kind")"
    tch_base_floor "$tch_ld_kind" "$tch_ld_version" "$tch_ld_name is $tch_ld_kind_name $tch_ld_version"
    AS_CASE([$tch_ld_minimum],
        [""], [],
        [none],
        [AC_MSG_ERROR([$tch_ld_name is $tch_ld_kind_name $tch_ld_version, which $tch_name does not work with])],
        [AS_VERSION_COMPARE([$tch_ld_version], [$tch_ld_minimum],
            [tch_needed="$tch_ld_kind_name $tch_ld_minimum or later"
             AC_MSG_ERROR([$tch_ld_name is $tch_ld_kind_name $tch_ld_version, but $tch_name needs $tch_needed])])])
    tch_fuse_ld=""
    AS_IF([test -z "$tch_ld" && test -n "$tch_banner"],
        [tch_fuse_ld="$(tch_picked_ld "$tch_lvflags" "$$1_LDFLAGS")"])
    AS_IF([test -n "$tch_fuse_ld"], [
        AC_MSG_CHECKING([whether $tch_lcc runs the linker $tch_fuse_ld asks for])
        AS_IF([tch_runs_fuse_ld "$tch_fuse_ld" "$tch_banner"],
            [AC_MSG_RESULT([yes])],
            [AC_MSG_RESULT([no])
             AC_MSG_ERROR([$tch_lcc ignores $tch_fuse_ld and runs another linker: $tch_banner])])
    ])
    # What LTO is to be given for each compiler that is Clang and has it, which
    # TCH_TEST_LINK gives again for the flags as they then stand.
    tch_lto_plugin_of "$tch_lvflags" "$$1_LDFLAGS"
    tch_lto_all "$$1_CFLAGS" "$$1_CXXFLAGS" check
    AS_IF([test -n "$tch_lto_any"], [
        tch_lto_said="${tch_lto_given@%:@ }"
        AC_MSG_RESULT([${tch_lto_said:-nothing}])
    ])
    tch_lto_ldflags "$$1_LDFLAGS" ""
    $1_LDFLAGS="$tch_lto_ldflags"
    tch_lto_added_$1="$tch_lto_added"
])

# TCH_MIN_DRIVER_GNU_AS(VAR, minimum version)
# Checks that the assembler that each compiler runs with the flags so far is no
# older than the minimum, a release of GNU binutils, if it is GNU as, which
# "none" refuses outright. GNU as is asked for its banner on its own, as one
# too old for what the compiler passes fails before giving one. It is found in
# the commands that the compiler prints, quoted or not, as "as" or "gas", maybe
# after a target, as several systems, such as OpenBSD, name GNU binutils with a
# g before them. Clang assembles itself unless told not to, which its own
# version covers. Linkers and the other tools are known by their banners,
# whatever their names.
AC_DEFUN([TCH_MIN_DRIVER_GNU_AS], [
    tch_as_drv_was="$tch_drv"
    for tch_as_drv in $tch_drivers; do
        tch_driver $tch_as_drv
        eval "tch_vflags=\"\$$1_$tch_suffix\""
        tch_as_of="$tch_name"
        test -z "$tch_c_cc" || test -z "$tch_cxx_cc" || tch_as_of="$tch_cc for $tch_name"
        AC_MSG_CHECKING([for the assembler of $tch_as_of])
        tch_as="$(LC_ALL=C $tch_cc $tch_clang $tch_cflags $tch_vflags -@%:@@%:@@%:@ -c \
            -x $tch_lang /dev/null -o /dev/null $tch_plain 2>&1 </dev/null |
            $SED -n -e 's/^ "\([[^"]]*\)".*/\1/p' -e t -e 's/^ \([[^ ]]*\).*/\1/p' |
            $EGREP '(^|/)([[^/]]*-)?g?as$' | $SED 1q)"
        tch_as_version=""
        AS_IF([test -n "$tch_as"],
            [tch_as_is="$(LC_ALL=C "$tch_as" --version 2>/dev/null </dev/null |
                tch_version_of)"
             AS_CASE([$tch_as_is], [GNU*], [tch_as_version="${tch_as_is@%:@* }"])])
        AS_IF([test -n "$tch_as_version"],
            [AC_MSG_RESULT([GNU as $tch_as_version])
             AS_CASE(["$2"],
                 [""], [],
                 [none],
                 [AC_MSG_ERROR([$tch_cc runs GNU as $tch_as_version, which $tch_name does not work with])],
                 [AS_VERSION_COMPARE([$tch_as_version], [$2],
                     [tch_needed="GNU as $2 or later"
                      AC_MSG_ERROR([$tch_cc runs GNU as $tch_as_version, but $tch_name needs $tch_needed])])])],
            [AC_MSG_RESULT([${tch_as:-none}])])
    done
    tch_driver "$tch_as_drv_was"
])

# TCH_TEST_LINK(VAR, [script], [failed-link retry flags])
# Checks that the linker links a test program correctly with the flags so far,
# as some link wrongly without failing: they misalign code or data, leave
# relocations that they do not know as they are, or write nothing, and, where
# the second argument is "script", as the build links with a linker script of
# its own, discard what the script says to KEEP or set symbols elsewhere than
# it does. Each compiler named compiles a part of it.
# Where it links wrongly or not at all, it is built with the retry flags
# (e.g. -Wa,-mno-relax -mno-relax, as some linkers misalign or do not link code
# left to linker relaxation), as tch_retry says, and if it then links
# correctly, so is what is built. LTO is given what TCH_LINKER gave it again,
# as Clang gives it to the compiler that it runs with the flags so far, and
# with the retry flags.
# Checks that the commands named in TCH_TOOLCHAIN take what the linker
# links, and that LTO works, where the flags enable it, failing as
# TCH_TEST_RESULT says otherwise, so also where the test program cannot be
# compiled or linked at all, as the build would then fail as well. The test
# program is an ELF one, so nothing is checked where what is built is not ELF.
# To come after TCH_LINKER, as LLD is asked about data, not functions.
AC_DEFUN([TCH_TEST_LINK], [
    tch_check_script=m4_if([$2], [script], [1], [0])
    AC_MSG_CHECKING([whether $tch_ld_name links correctly for $tch_name])
    tch_lto_track="${tch_lto_added_$1+set}"
    _TCH_LINK_FLAGS([$1])
    tch_lto_plugin_of "$tch_lvflags" "$$1_LDFLAGS"
    AS_IF([test -n "$tch_lto_track"], [
        tch_lto_all "$$1_CFLAGS" "$$1_CXXFLAGS"
        tch_lto_ldflags "$$1_LDFLAGS" "$tch_lto_added_$1"
        $1_LDFLAGS="$tch_lto_ldflags"
        tch_lto_added_$1="$tch_lto_added"
    ])
    tch_lto_now="${tch_lto_added_$1-}"
    tch_write_test
    tch_test_link "$$1_CFLAGS" "$$1_CXXFLAGS" "$$1_LDFLAGS"
    tch_retry_by=""
    tch_retry_flags="$3"
    AS_CASE([$tch_retry_flags:$tch_test_error], [?*:WRONG*|?*:LINK*|?*:LTO*], [
        tch_first_error="$tch_test_error"
        tch_first_compiler="$tch_test_compiler"
        AS_IF([tch_retry "$$1_CFLAGS" "$$1_CXXFLAGS" "$$1_LDFLAGS"],
            [AS_CASE([$tch_test_error],
                [""], [tch_retry_by=", with $tch_retry_c$tch_retry_cxx"
                       AS_IF([test -n "$tch_retry_c" && test -n "$tch_retry_cxx"],
                           [AS_IF([test "x$tch_retry_c" = "x$tch_retry_cxx"],
                               [tch_retry_by=", with $tch_retry_c"],
                               [tch_retry_by=", with $tch_retry_c for C and $tch_retry_cxx for C++"])])
                       AS_IF([test -n "$tch_retry_c"],
                           [$1_CFLAGS="$$1_CFLAGS $tch_retry_c"])
                       AS_IF([test -n "$tch_retry_cxx"],
                           [$1_CXXFLAGS="$$1_CXXFLAGS $tch_retry_cxx"])
                       $1_LDFLAGS="$tch_retry_ldflags"
                       AS_IF([test -n "$tch_lto_track"],
                           [tch_lto_added_$1="$tch_lto_added"])],
                [COMPILE*|LINK*], [tch_test_error="$tch_first_error"
                                   tch_test_compiler="$tch_first_compiler"])],
            [tch_test_error="$tch_first_error"
             tch_test_compiler="$tch_first_compiler"])
    ])
    TCH_TEST_RESULT([$tch_retry_by])
])

# TCH_TEST_LINK_WITH(VAR, flags variable)
# Checks the same of the test program compiled with the flags that a variable
# holds in place of the C flags given, or the C++ flags given for C++, for what
# the build compiles with those. To come after TCH_TEST_LINK, which tells
# which retry flags to add.
AC_DEFUN([TCH_TEST_LINK_WITH], [
    _TCH_LANG_DRIVER
    AC_MSG_CHECKING([whether $tch_ld_name links correctly with $2 for $tch_name])
    AC_LANG_CASE([C++],
        [tch_given_cflags="$tch_cxx_flags"
         tch_cxx_flags="$(tch_flags_without probe $$2)"],
        [tch_given_cflags="$tch_c_flags"
         tch_c_flags="$(tch_flags_without probe $$2)"])
    tch_link_driver
    tch_test_link "$$1_CFLAGS" "$$1_CXXFLAGS" "$$1_LDFLAGS"
    AC_LANG_CASE([C++],
        [tch_cxx_flags="$tch_given_cflags"],
        [tch_c_flags="$tch_given_cflags"])
    tch_link_driver
    TCH_TEST_RESULT
])

# TCH_TEST_LINK_SCRIPT(VAR, script, sources, pattern)
# Compiles sources of the build's own, given as the names of C files, or of C++
# ones for C++, with the flags so far and without LTO, as the test program is,
# and links them with a linker script of the build's own and the linker flags
# so far, stopping as TCH_TEST_RESULT says where that fails, or goes wrong, as
# the pattern, an extended regular expression for what the script's assertions
# say, tells. The files' names start with conftest, for configure to remove
# them, and the sources' end in .c. To come after an AC_MSG_CHECKING of the
# build's own.
AC_DEFUN([TCH_TEST_LINK_SCRIPT], [
    _TCH_LANG_DRIVER
    tch_test_script "$$1_CFLAGS" "$$1_CXXFLAGS" "$$1_LDFLAGS" '$2' '$4' $3
    TCH_TEST_RESULT
])

# TCH_TEST_RESULT([what to add to yes])
# Ends a check that ran tch_test_link or tch_test_script: with yes, or
# else with an error that says what went wrong, and why.
AC_DEFUN([TCH_TEST_RESULT], [
    AS_CASE([$tch_test_error],
        [""], [AC_MSG_RESULT([yes$1])],
        [SKIP], [AC_MSG_RESULT([not checked, as the objects are not ELF ones])],
        [AC_MSG_RESULT([no])])
    tch_why="${tch_test_error#* }"
    AS_CASE([$tch_test_error],
        [""|SKIP], [],
        [COMPILE*],
        [AC_MSG_ERROR([$tch_test_compiler cannot compile a test program for $tch_name: $tch_why])],
        [LINK*],
        [AC_MSG_ERROR([$tch_ld_name cannot link a test program for $tch_name: $tch_why])],
        [WRONG*], [AC_MSG_ERROR([$tch_ld_name links a test program wrongly: $tch_why])],
        [LTO*],
        [AC_MSG_ERROR([LTO does not work with $tch_lcc and $tch_ld_name: $tch_why])],
        [eval "tch_command=\"\$${tch_test_error%% *}\""
         AC_MSG_ERROR([$tch_command does not take what $tch_ld_name links: $tch_why])])
])

# TCH_LINKER_HAS_FLAG(VAR, flag, [action if not taken])
# Adds a flag to <VAR>_LDFLAGS if the help of the linker lists it, as older
# versions of GNU ld take unknown flags for different ones (-no-pie for
# -n -o -pie).
AC_DEFUN([TCH_LINKER_HAS_FLAG], [
    _TCH_LINK_FLAGS([$1])
    AC_MSG_CHECKING([whether $tch_ld_name accepts $2])
    AS_IF([tch_ld_lists_flag '$2' "$tch_lvflags" "$$1_LDFLAGS"],
        [AC_MSG_RESULT([yes])
         $1_LDFLAGS="$$1_LDFLAGS $(tch_ld_flag $2)"],
        [AC_MSG_RESULT([no])
         $3])
])

# TCH_LINKER_HAS_Z_FLAG(VAR, keyword, [action if not taken])
# Adds -z <keyword> to <VAR>_LDFLAGS unless the linker mentions it when linking
# nothing with them, as LLD lists no keywords in its help and newer versions of
# GNU ld stop at --version before warning of unknown ones. Any mention counts,
# as gold does not call it an error, as does one of -z itself, which linkers of
# other formats than ELF may not know.
AC_DEFUN([TCH_LINKER_HAS_Z_FLAG], [
    _TCH_LINK_FLAGS([$1])
    AC_MSG_CHECKING([whether $tch_ld_name accepts -z $2 for $tch_name])
    AS_IF([tch_ld_link_nothing "$tch_lvflags" "$$1_LDFLAGS" -z $2 |
           $EGREP -q '[[^-[:alnum:]]](-z|$2)([[^-[:alnum:]]]|$)'],
        [AC_MSG_RESULT([no])
         $3],
        [AC_MSG_RESULT([yes])
         $1_LDFLAGS="$$1_LDFLAGS $(tch_ld_flag -z $2)"])
])

# TCH_DRIVER_HAS_LINK_FLAG(VAR, flag, [action if not taken])
# Adds a flag to <VAR>_LDFLAGS if the compiler that links, where it links,
# takes it when linking, as tch_links_with_flag says.
AC_DEFUN([TCH_DRIVER_HAS_LINK_FLAG], [
    _TCH_LINK_FLAGS([$1])
    AC_MSG_CHECKING([whether $tch_lcc accepts $2 when linking for $tch_name])
    AS_IF([test -z "$tch_ld" && tch_links_with_flag '$2' "$tch_lvflags" "$$1_LDFLAGS"],
        [AC_MSG_RESULT([yes])
         $1_LDFLAGS="$$1_LDFLAGS $2"],
        [AC_MSG_RESULT([no])
         $3])
])

# TCH_DRIVER_LINKS_WITH(VAR, flags, [action if not taken])
# Adds flags, as <VAR>_LDFLAGS takes them, to <VAR>_LDFLAGS if the test program
# that tch_test_link links then still links correctly, and is taken by the
# commands named in TCH_TOOLCHAIN, for flags that change what is linked
# (e.g. -z pack-relative-relocs), where what is built is ELF, as the test
# program is an ELF one. To come after TCH_LINKER.
AC_DEFUN([TCH_DRIVER_LINKS_WITH], [
    AC_MSG_CHECKING([whether $tch_ld_name links correctly with $2 for $tch_name])
    tch_write_test
    tch_test_link "$$1_CFLAGS" "$$1_CXXFLAGS" "$$1_LDFLAGS $2"
    AS_IF([test -z "$tch_test_error"],
        [AC_MSG_RESULT([yes])
         $1_LDFLAGS="$$1_LDFLAGS $2"],
        [AC_MSG_RESULT([no])
         $3])
])

# TCH_TOOL(variable, what needs it, minimums)
# Checks that the command that a variable holds is no older than the minimum
# given for what it is, by its banner, as tch_tool_version tells, the minimums
# given as words in pairs (e.g. "GNU 2.38 LLVM 8" or "NASM 2.12", or
# "LD 2.38 GOLD 2.38 LLD 8" for a linker), which "none" refuses outright. A
# command of none of those given passes.
AC_DEFUN([TCH_TOOL], [
    AC_MSG_CHECKING([for the version of $$1])
    tch_tool="$(tch_tool_version $$1)"
    tch_tool_kind="${tch_tool%% *}"
    tch_tool_said="unknown"
    AS_IF([test -n "$tch_tool"],
        [tch_tool_said="$(tch_tool_kind_name "$tch_tool_kind") ${tch_tool@%:@* }"])
    AC_MSG_RESULT([$tch_tool_said])
    tch_tool_minimum=""
    tch_tool_word_kind=""
    for tch_tool_word in $3; do
        if test -z "$tch_tool_word_kind"; then
            tch_tool_word_kind="$tch_tool_word"
        else
            test "x$tch_tool_word_kind" != "x$tch_tool_kind" ||
                tch_tool_minimum="$tch_tool_word"
            tch_tool_word_kind=""
        fi
    done
    tch_tool_is="$$1 is $(tch_tool_kind_name "$tch_tool_kind" of) ${tch_tool#* }"
    test -z "$tch_tool" || tch_base_floor "$tch_tool_kind" "${tch_tool@%:@* }" "$tch_tool_is"
    AS_CASE([$tch_tool_minimum],
        [""], [],
        [none], [AC_MSG_ERROR([$tch_tool_is, which $2 does not work with])],
        [AS_VERSION_COMPARE([${tch_tool@%:@* }], [$tch_tool_minimum],
            [tch_needed="$(tch_tool_kind_name "$tch_tool_kind") $tch_tool_minimum or later"
             AC_MSG_ERROR([$tch_tool_is, but $2 needs $tch_needed])])])
])

# TCH_PATH_CHARACTER(what the path is, path, characters, what to do)
# Stops where a path holds one of the characters, given as words, where the
# words space, tab, and newline stand for those, as the build cannot take them
# in it, saying what to do about it. To come between an AC_MSG_CHECKING and an
# AC_MSG_RESULT that sees no such character.
AC_DEFUN([TCH_PATH_CHARACTER], [
    tch_path=$2
    for tch_char in $3; do
        AS_CASE([$tch_char],
            [space], [tch_find=" "
                      tch_said="a space"],
            [tab], [tch_find="$(printf '\t')"
                    tch_said="a tab"],
            [newline], [tch_find="
"
                        tch_said="a newline"],
            [tch_find="$tch_char"
             tch_said="'$tch_char'"])
        AS_CASE([$tch_path],
            [*"$tch_find"*],
            [AC_MSG_RESULT([no])
             AC_MSG_ERROR([$1 contains $tch_said; $4])])
    done
])

# TCH_PACK_RELATIVE_RELOCS(VAR)
# Packs relative relocations, as RELR tables take a fraction of the room, where
# the linker can, and the test program that tch_test_link links then still
# links correctly and is taken by the commands named in TCH_TOOLCHAIN, as
# older ones do not know RELR, where what is built is ELF. LLD before 15 only
# knows --pack-dyn-relocs. To come after TCH_LINKER, as TCH_TEST_LINK does.
AC_DEFUN([TCH_PACK_RELATIVE_RELOCS], [
    _TCH_LINK_FLAGS([$1])
    tch_unpacked_ldflags="$$1_LDFLAGS"
    TCH_LINKER_HAS_Z_FLAG([$1], [pack-relative-relocs], [
        AC_MSG_CHECKING([whether $tch_ld_name accepts --pack-dyn-relocs])
        AS_IF([tch_ld_lists_flag '--pack-dyn-relocs' "$tch_lvflags" "$$1_LDFLAGS"],
            [AC_MSG_RESULT([yes])
             $1_LDFLAGS="$$1_LDFLAGS $(tch_ld_flag --pack-dyn-relocs=relr)"],
            [AC_MSG_RESULT([no])])
    ])
    AS_IF([test "x$$1_LDFLAGS" != "x$tch_unpacked_ldflags"], [
        AC_MSG_CHECKING([whether relative relocations can be packed for $tch_name])
        tch_write_test
        tch_test_link "$$1_CFLAGS" "$$1_CXXFLAGS" "$$1_LDFLAGS"
        AS_IF([test -z "$tch_test_error"],
            [AC_MSG_RESULT([yes])],
            [AC_MSG_RESULT([no])
             $1_LDFLAGS="$tch_unpacked_ldflags"])
    ])
])
