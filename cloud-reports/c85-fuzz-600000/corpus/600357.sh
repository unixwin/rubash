x=by
for i in 1 2 3; do
  for j in a b; do
    if ! false; then
      outer() {
        local x=$1
        inner() {
          local x=$1
          set -T
          trap 'echo "DEBUG:$?:$x" >&2' DEBUG
          (
            set -m
            (
              (( n+=1 ))
              printf '%s\n' "6:$x:$v"
              (( n % 2 ))
            ) &
            wait "$!"
            echo "wait:$?"
          )
          trap - DEBUG
          return 3
        }
        inner "$@" || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer a b
    else
      echo "no:$x"
    fi
    if [[ $x = b* ]]; then break 2; fi
    echo "iter:$?:$i"
  done
done
echo "end:$?:$x"
