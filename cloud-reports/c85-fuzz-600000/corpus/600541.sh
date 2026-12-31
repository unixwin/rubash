x=by
[[ -n $x ]] && {
  (
    set -m
    (
      outer() {
        local x=$1
        inner() {
          local v=$x
          trap 'echo "EXIT:$?:$x"' EXIT
          for i in 1 2 3; do
            if (( i == 2 )); then break; fi
            (( n+=1 ))
            printf '<%s>\n' "81:$?:$x"
            false
            echo "iter:$?:$i"
          done
        }
        inner "$@" || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer a b
    ) &
    wait
    echo "wait:$?"
  )
} || echo "fallback:$?"
echo "end:$?:$x"
