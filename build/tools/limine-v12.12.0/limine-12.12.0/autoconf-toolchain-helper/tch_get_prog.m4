# TCH_GET_PROG(UPPERCASEVAR, [default command], ['tool' if toolchain],
#              ['no-err' to warn instead of fail])
# Sets VAR to the absolute path of the program that the user gives, or else
# of the default, failing, or warning, where none is found. TCH_<VAR>_FOUND
# says whether one was.
AC_DEFUN([TCH_GET_PROG], [
    AC_REQUIRE([TCH_REL2ABS])
    if test "x${$1+set}" = "xset"; then
        tch_first_elem="$(tch_rel2abs $(printf '%s\n' "$$1" | cut -f 1 -d " "))"
        case "$tch_first_elem" in
            "")
                tch_first_elem="$$1"
                TCH_$1_FOUND=no
                ;;
            /*)
                AC_MSG_CHECKING([for $tch_first_elem])
                if test -f "$tch_first_elem" && test -x "$tch_first_elem"; then
                    $1="$(tch_rel2abs "$$1")"
                    TCH_$1_FOUND=yes
                else
                    TCH_$1_FOUND=no
                fi
                AC_MSG_RESULT([$TCH_$1_FOUND])
                ;;
            *)
                AC_CHECK_PROG([TCH_$1_FOUND], [$tch_first_elem], [yes])
                ;;
        esac
    else
        if ! test -z "$2"; then
            if test "x$3" = "xtool"; then
                tch_first_elem="$2"
                AC_CHECK_TOOL([TCH_$1_FOUND], [$2], [no])
                if ! test "x$TCH_$1_FOUND" = "xno"; then
                    $1="$(tch_rel2abs "$TCH_$1_FOUND")"
                    TCH_$1_FOUND=yes
                fi
            else
                tch_first_elem="$(tch_rel2abs $(printf '%s\n' "$2" | cut -f 1 -d " "))"
                if test -z "$tch_first_elem"; then
                    tch_first_elem="$2"
                    TCH_$1_FOUND=no
                else
                    AC_CHECK_PROG([TCH_$1_FOUND], [$tch_first_elem], [yes])
                fi
                if test "x$TCH_$1_FOUND" = "xyes"; then
                    $1="$(tch_rel2abs "$2")"
                fi
            fi
        else
            tch_first_elem=""
            TCH_$1_FOUND=no
        fi
    fi

    if ! test "x$TCH_$1_FOUND" = "xyes"; then
        tch_invalid="${tch_first_elem:+$tch_first_elem invalid, }set $1 to a valid program"
        if test "x$4" = "xno-err"; then
            AC_MSG_WARN([$tch_invalid])
        else
            AC_MSG_ERROR([$tch_invalid])
        fi
    fi
])
