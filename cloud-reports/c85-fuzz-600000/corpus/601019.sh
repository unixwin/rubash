x=ab
set -o pipefail
{
  (
    (
      {
        i=0
        until (( i >= 2 )); do
          (( ++i ))
          echo "iter:$?:$i"
          outer() {
            local x=$1
            inner() {
              local x=$1
              (( n+=1 ))
              printf '%s ' "20:$x"
              echo "err:$x" >&2
              return 3
            }
            inner "$@" || echo "caught:$?"
            echo "fn:$?:$x"
          }
          outer a b
          if (( i > 1 )); then break; fi
        done
      } 3>&1 >out 2>&3
      echo "fd:$?"
      cat out
      exit "$?"
    ) &
    wait -n -p who
    echo "wait:$?:${who:+set}"
  )
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
