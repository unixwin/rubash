x=ab
(
  set -m
  (
    [[ -n $x ]] && {
      set -o pipefail
      {
        outer() {
          local x=$1
          inner() {
            local x=$1
            i=0
            until (( i >= 3 )); do
              (( ++i ))
              if [[ $x = b* ]]; then continue; fi
              x+=z
              printf '%s\n' "87:$x:$1:$#"
              (exit 7)
              echo "iter:$?:$i"
            done
          }
          inner a "$x" || echo "caught:$?"
          echo "fn:$?:$x"
        }
        outer bx
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    } || echo "fallback:$?"
    exit "$?"
  ) &
  wait
  echo "wait:$?"
)
