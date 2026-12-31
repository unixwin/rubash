x=a
(( $# == 0 )) && {
  for ((i=1;i<=2;i++)); do
    for j in a b; do
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          set -T
          trap 'echo "DEBUG:$?:$x" >&2' DEBUG
          {
            read -r v
            (( n+=1 ))
            printf '%s\n' "83:$x:$i:$j" >&2
            echo "err:$x" >&2
          } 3>&1 >out 2>&3 <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          trap - DEBUG
          return 0
        }
        ! inner "$x" next
        echo "fn:$?:$x"
      }
      outer a b
      if (( i == 2 )); then break 2; fi
      :
    done
  done
} || echo "fallback:$?"
