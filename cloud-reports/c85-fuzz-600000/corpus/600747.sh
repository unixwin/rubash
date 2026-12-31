x=ax
set -o pipefail
{
  trap 'echo "ERR:$?:$x"' ERR
  [[ -n $x ]] && {
    (
      (
        outer() {
          local x=$1
          inner() {
            local x=$1
            {
              read -r v
              (( n+=1 ))
              printf '%s\n' "19:$x"
              [[ $x = a* ]]
            } 2>out <<<"in-$x"
            echo "fd:$?"
            cat out
          }
          ! inner a "$x"
          echo "fn:$?:$x"
        }
        outer ab "$x"
        exit 3
      ) &
      wait
      echo "wait:$?"
    )
  } || echo "fallback:$?"
  trap - ERR
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
