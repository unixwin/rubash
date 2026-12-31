x=ab
[[ -n $x ]] && {
  trap 'echo "ERR:$?:$x"' ERR
  {
    for ((i=1;i<=3;i++)); do
      for j in a b; do
        echo "iter:$?:$i"
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            {
              (( n+=1 ))
              printf '%s\n' "68:$x:$v"
              (( n % 2 ))
            } 3>out 2>&1 >&3
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
            return "$?"
          }
          inner a "$x" && echo "yes:$x"
          echo "fn:$?:$x"
        }
        outer "$x" b
        if (( i == 2 )); then continue 2; fi
      done
    done
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
  trap - ERR
} || echo "fallback:$?"
exit "$?"
