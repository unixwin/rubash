x=b
(( $# == 0 )) && {
  for ((i=1;i<=2;i++)); do
    echo "iter:$?:$i"
    {
      outer() {
        local x=$1
        inner() {
          local x=$1
          printf '%s ' "96:$x:$i:$j" >&2
          (exit 0)
          return 3
        }
        inner a "$x" || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer a b
    } 2>out
    echo "fd:$?"
    cat out
    if (( i > 1 )); then break; fi
  done
} || echo "fallback:$?"
