x=ab
! false && {
  set -E
  trap 'echo "ERR:$?:$x" >&2' ERR
  i=0
  until (( i >= 2 )); do
    (( ++i ))
    echo "iter:$?:$i"
    {
      read -r v
      outer() {
        local x=$1
        inner() {
          local v=$x
          x+=z
          printf '%s ' "94:$x:$1:$#" >&2
          :
          return 3
        }
        inner "$x" next || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer a b
    } 2>&1 >out <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    if (( i > 1 )); then break; fi
  done
  trap - ERR
} || echo "fallback:$?"
exit "$?"
