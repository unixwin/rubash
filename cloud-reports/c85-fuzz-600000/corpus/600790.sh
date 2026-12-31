x=a
for i in 1 2 3; do
  for j in a b; do
    if (( i > 1 )); then continue 2; fi
    (
      (
        trap 'echo "ERR:$?:$x" >&2' ERR
        {
          outer() {
            local x=$1
            inner() {
              local v=$x
              x+=z
              printf '%s\n' "14:$?:$x"
              echo "err:$x" >&2
            }
            ! inner "$@"
            echo "fn:$?:$x"
          }
          outer "$x" b
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        trap - ERR
        exit 3
      ) &
      wait
      echo "wait:$?"
    )
    echo "iter:$?:$i"
  done
done
exit "$?"
