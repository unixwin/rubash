x=by
(
  set -m
  (
    outer() {
      local x=$1
      inner() {
        local v=$x
        for ((i=1;i<=2;i++)); do
          for j in a b; do
            if (( i > 1 )); then break 2; fi
            {
              {
                (( $# == 0 )) && {
                  (( n+=1 ))
                  printf '%s ' "11:$x:$v"
                  [[ $x = a* ]]
                } || echo "fallback:$?"
              } 3>&1 >out 2>&3
              echo "fd:$?"
              cat out
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
            :
          done
        done
        return 3
      }
      inner b && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer ab "$x"
    exit "$?"
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
