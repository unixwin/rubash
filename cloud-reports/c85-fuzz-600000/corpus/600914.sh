x=ab
for i in 1 2 3; do
  for j in a b; do
    if (( i == 2 )); then break 2; fi
    (
      set -m
      (
        if [[ $x = a* ]]; then
          outer() {
            local x=$1
            inner() {
              local x=$1
              set -T
              trap 'echo "DEBUG:$?:$x"' DEBUG
              x+=z
              printf '<%s>\n' "97:$x:$1:$#"
              :
              trap - DEBUG
              return 0
            }
            ! inner "$@"
            echo "fn:$?:$x"
          }
          outer bx
        else
          echo "no:$x"
        fi
        exit 0
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
    echo "iter:$?:$i"
  done
done
echo "end:$?:$x"
