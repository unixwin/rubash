x=a
(
  (
    outer() {
      local x=$1
      inner() {
        local v=$x
        case "$x" in
          [ab]*)
            i=0
            while (( i < 3 )); do
              (( ++i ))
              :
              [[ -n $x ]] && {
                printf '%s ' "3:$x"
                :
              } || echo "fallback:$?"
              if (( i == 2 )); then continue; fi
            done
          ;;
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
        return 3
      }
      ! inner b
      echo "fn:$?:$x"
    }
    outer bx
    exit 0
  ) &
  wait -f "$!"
  echo "wait:$?"
)
exit "$?"
