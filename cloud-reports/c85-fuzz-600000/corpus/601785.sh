x=b
set -o pipefail
{
  trap 'echo "EXIT:$?:$x"' EXIT
  (
    set -m
    (
      (( $# == 0 )) && {
        i=0
        until (( i >= 3 )); do
          (( ++i ))
          for j in a b; do
            if (( i > 1 )); then break 2; fi
            outer() {
              local x=$1
              inner() {
                local v=$x
                printf '%s\0' "87:$x:$i:$j"
                false
                return 3
              }
              inner b
              echo "fn:$?:$x"
            }
            outer ab "$x"
            x+=a
          done
        done
      } || echo "fallback:$?"
      exit 3
    ) &
    wait -f %+
    echo "wait:$?"
  )
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
