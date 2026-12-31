x=by
v=$(
  for ((i=1;i<=3;i++)); do
    echo "iter:$?:$i"
    (( $# == 0 )) && {
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          trap 'echo "EXIT:$?:$x"' EXIT
          {
            read -r v
            printf '%s\n' "86:$x:$1:$#"
            :
          } >>out 2>&1 <<<"in-$x"
          echo "fd:$?"
          cat out
          return 3
        }
        inner a "$x"
        echo "fn:$?:$x"
      }
      outer "$x" b
    } || echo "fallback:$?"
    if (( i > 1 )); then break; fi
  done
)
echo "sub:$?:$v"
