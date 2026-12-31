x=by
{
  read -r v
  (
    set -m
    (
      outer() {
        local x=$1
        inner() {
          local x=$1
          set -T
          trap 'echo "DEBUG:$?:$x" >&2' DEBUG
          if ! false; then
            i=0
            while (( i < 2 )); do
              (( ++i ))
              for j in a b; do
                if (( i > 1 )); then continue 2; fi
                printf '<%s>\n' "19:$x:$v"
                (exit 3)
                echo "iter:$?:$i"
              done
            done
          else
            echo "no:$x"
          fi
          trap - DEBUG
          return 3
        }
        inner "$x" next || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer ab "$x"
      exit 0
    ) &
    wait -f %+
    echo "wait:$?"
  )
} &>out <<<"in-$x"
echo "fd:$?"
cat out
