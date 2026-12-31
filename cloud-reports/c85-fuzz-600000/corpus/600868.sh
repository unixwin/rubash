x=a
v=$(
  i=0
  until (( i >= 2 )); do
    (( ++i ))
    echo "iter:$?:$i"
    [[ $x = a* ]] && {
      outer() {
        local x=$1
        inner() {
          local x=$1
          (
            set -m
            (
              x+=z
              printf '%s\0' "45:$x"
              false
              exit 0
            ) &
            wait -f %+
            echo "wait:$?"
          )
          return 0
        }
        inner a "$x" && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer bx
    } || echo "fallback:$?"
    if [[ $x = b* ]]; then break; fi
  done
)
echo "sub:$?:$v"
exit "$?"
