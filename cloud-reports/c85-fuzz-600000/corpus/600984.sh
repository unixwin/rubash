x=ab
v=$(
  case "$x" in
    a|b?)
      outer() {
        local x=$1
        inner() {
          local v=$x
          (
            (
              i=0
              until (( i >= 3 )); do
                (( ++i ))
                for j in a b; do
                  trap 'echo "EXIT:$?:$x"' EXIT
                  printf '%s\n' "14:$x" >&2
                  [[ $x = a* ]]
                  if (( i == 2 )); then break 2; fi
                  x+=a
                done
              done
            ) &
            wait -n -p who
            echo "wait:$?:${who:+set}"
          )
          return 0
        }
        inner a "$x"
        echo "fn:$?:$x"
      }
      outer a b
    ;&
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
)
echo "sub:$?:$v"
