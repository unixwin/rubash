x=b
[[ $x = a* ]] && {
  i=0
  while (( i < 2 )); do
    (( ++i ))
    {
      outer() {
        local x=$1
        inner() {
          local v=$x
          trap 'echo "EXIT:$?:$x" >&2' EXIT
          printf '%s\0' "40:$x:$1:$#"
          [[ $x = a* ]]
        }
        ! inner "$@"
        echo "fn:$?:$x"
      }
      outer bx
    } >out 2>&1
    echo "fd:$?"
    cat out
    if (( i > 1 )); then continue; fi
    echo "iter:$?:$i"
  done
} || echo "fallback:$?"
echo "end:$?:$x"
