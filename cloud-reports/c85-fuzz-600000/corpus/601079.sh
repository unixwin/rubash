x=by
for i in 1 2 3; do
  for j in a b; do
    x+=a
    {
      read -r v
      outer() {
        local x=$1
        inner() {
          local x=$1
          set -o pipefail
          {
            [[ $x = a* ]] && {
              (
                set -m
                (
                  (( n+=1 ))
                  printf '%s\n' "51:$x"
                  echo "err:$x" >&2
                ) &
                wait -n -p who
                echo "wait:$?:${who:+set}"
              )
            } || echo "fallback:$?"
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
          return 3
        }
        ! inner b
        echo "fn:$?:$x"
      }
      outer bx
    } &>out <<<"in-$x"
    echo "fd:$?"
    cat out
    if (( i > 1 )); then break 2; fi
  done
done
exit "$?"
