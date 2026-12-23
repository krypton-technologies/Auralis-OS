# TCH_REL2ABS
# Defines tch_rel2abs, which prints a command, given as words, with its first
# word made an absolute path where it has a directory.
AC_DEFUN([TCH_REL2ABS], [
tch_rel2abs() {
    tch_rel2abs_first=true
    for tch_rel2abs_word in $[1]; do
        if test $tch_rel2abs_first = true; then
            case "$tch_rel2abs_word" in
                /*)
                    printf "%s" "$tch_rel2abs_word"
                    ;;
                */*)
                    if test -d "$(dirname "$tch_rel2abs_word")"; then
                        printf "%s" "$(cd "$(dirname "$tch_rel2abs_word")" && pwd -P)/$(basename "$tch_rel2abs_word")"
                    else
                        return 1
                    fi
                    ;;
                *)
                    printf "%s" "$tch_rel2abs_word"
                    ;;
            esac
            tch_rel2abs_first=false
        else
            printf " %s" "$tch_rel2abs_word"
        fi
    done
    printf "\n"
}
])
