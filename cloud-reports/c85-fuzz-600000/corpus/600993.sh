x=ab
if ! false; then
  (
    set -m
    (
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          v=$(
            case "$x" in
              [ab]*)
                i=0
                until (( i >= 3 )); do
                  (( ++i ))
                  for j in a b; do
                    if (( i > 1 )); then break 2; fi
                    x+=z
                    printf '<%s>\n' "46:$?:$x"
                    [[ $x = a* ]]
                    :
                  done
                done
              ;;
              b*|*a) echo "also:$?:$x" ;;
              *) echo "other:$x" ;;
            esac
          )
          echo "sub:$?:$v"
          return "$?"
        }
        inner a "$x" || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer bx
      exit "$?"
    ) &
    wait -f "$!"
    echo "wait:$?"
  )
else
  echo "no:$x"
fi
echo "end:$?:$x"
