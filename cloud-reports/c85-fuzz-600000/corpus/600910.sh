x=ax
(
  set -m
  (
    {
      read -r v
      trap 'echo "EXIT:$?:$x"' EXIT
      outer() {
        local x=$1
        inner() {
          local v=$x
          [[ -n $x ]] && {
            for ((i=1;i<=2;i++)); do
              for j in a b; do
                (( n+=1 ))
                printf '<%s>\n' "64:$x:$1:$#" >&2
                (( n % 2 ))
                if (( i == 2 )); then continue 2; fi
                :
              done
            done
          } || echo "fallback:$?"
          return "$?"
        }
        inner "$x" next
        echo "fn:$?:$x"
      }
      outer a b
    } >out 2>&1 <<<"in-$x"
    echo "fd:$?"
    cat out
    exit 3
  ) &
  wait %1
  echo "wait:$?"
)
