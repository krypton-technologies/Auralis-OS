# TCH_COMPILER_VERSION(what is built, minimum GCC version,
#                      [minimum Clang version])
# Checks that each compiler that TCH_TOOLCHAIN names, which tells GCC from
# Clang, is no older than any minimum given for it, which "none" refuses
# outright.
AC_DEFUN([TCH_COMPILER_VERSION], [
    tch_version_drv_was="$tch_drv"
    for tch_version_drv in $tch_drivers; do
        tch_driver $tch_version_drv
        AS_IF([test "x$tch_cc_is_clang" = "xyes"],
            [tch_compiler="Clang"
             tch_minimum="$3"
             tch_other="GCC"
             tch_other_minimum="$2"],
            [tch_compiler="GCC"
             tch_minimum="$2"
             tch_other="Clang"
             tch_other_minimum="$3"])
        AC_MSG_CHECKING([whether $1 works with $tch_cc])
        AS_CASE([$tch_minimum],
            [""], [AC_MSG_RESULT([yes])],
            [none],
            [AC_MSG_RESULT([no])
             AS_CASE([$tch_other_minimum],
                 [""|none], [AC_MSG_ERROR([$tch_cc is $tch_compiler, which $1 does not work with])],
                 [AC_MSG_ERROR([$tch_cc is $tch_compiler, but $1 needs $tch_other $tch_other_minimum or later])])],
            [AS_VERSION_COMPARE([$tch_cc_version], [$tch_minimum],
                [AC_MSG_RESULT([no])
                 tch_needed="$tch_compiler $tch_minimum or later"
                 AC_MSG_ERROR([$tch_cc is $tch_compiler $tch_cc_version, but $1 needs $tch_needed])],
                [AC_MSG_RESULT([yes])],
                [AC_MSG_RESULT([yes])])])
    done
    tch_driver "$tch_version_drv_was"
])
