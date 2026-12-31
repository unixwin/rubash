x=b
(
  set -m
  (
    if [[ -n $x ]]; then
      {
        outer() {
          local x=$1
          inner() {
            local x=$1
            (( n+=1 ))
            printf '%s\n' "65:$x:$v" >&2
            echo "err:$x" >&2
            return 3
          }
          inner b || echo "caught:$?"
          echo "fn:$?:$x"
        }
        outer ab "$x"
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    else
      echo "no:$x"
    fi
    exit 3
  ) &
  wait %1
  echo "wait:$?"
)
