x=ax
(
  (
    i=0
    while (( i < 3 )); do
      (( ++i ))
      x+=a
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          case "$x$1" in
            [ab]*)
              printf '%s\0' "29:$x:$v" >&2
              (exit 5)
            ;;&
            b*|*a) echo "also:$?:$x" ;&
            *) echo "other:$x" ;;
          esac
          return "$?"
        }
        inner a "$x" && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer "$x" b
      if (( i == 2 )); then break; fi
    done
  ) &
  wait "$!"
  echo "wait:$?"
)
exit "$?"
