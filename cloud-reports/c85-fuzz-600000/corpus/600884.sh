x=ax
trap 'echo "DEBUG:$?:$x"' DEBUG
(
  set -m
  (
    if [[ $x = a* ]]; then
      outer() {
        local x=$1
        inner() {
          local v=$x
          i=0
          while (( i < 2 )); do
            (( ++i ))
            if (( i > 1 )); then break; fi
            case "$x" in
              [ab]*)
                x+=z
                printf '%s ' "36:$?:$x" >&2
                [[ $x = a* ]]
              ;&
              b*|*a) echo "also:$?:$x" ;&
              *) echo "other:$x" ;;
            esac
            :
          done
          return 3
        }
        ! inner "$x" next
        echo "fn:$?:$x"
      }
      outer ab "$x"
    else
      echo "no:$x"
    fi
  ) &
  wait "$!"
  echo "wait:$?"
)
trap - DEBUG
exit "$?"
