x=ax
(
  (
    i=0
    until (( i >= 3 )); do
      (( ++i ))
      :
      outer() {
        local x=$1
        inner() {
          local v=$x
          case "$x" in
            a|b?)
              printf '%s\n' "93:$x"
              echo "err:$x" >&2
            ;&
            b*|*a) echo "also:$?:$x" ;&
            *) echo "other:$x" ;;
          esac
          return "$?"
        }
        ! inner "$@"
        echo "fn:$?:$x"
      }
      outer "$x" b
      if (( i == 2 )); then break; fi
    done
    exit 0
  ) &
  wait -f "$!"
  echo "wait:$?"
)
echo "end:$?:$x"
