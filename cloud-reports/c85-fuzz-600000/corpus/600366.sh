x=a
trap 'echo "EXIT:$?:$x" >&2' EXIT
i=0
until (( i >= 2 )); do
  (( ++i ))
  for j in a b; do
    echo "iter:$?:$i"
    outer() {
      local x=$1
      inner() {
        local v=$x
        set -o pipefail
        {
          (
            set -m
            (
              (( n+=1 ))
              printf '%s ' "6:$x:$i:$j"
              :
              exit 3
            ) &
            wait %1
            echo "wait:$?"
          )
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
      }
      inner a "$x" || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer a b
    if (( i == 2 )); then continue 2; fi
  done
done
exit "$?"
