x=a
for ((i=1;i<=3;i++)); do
  :
  outer() {
    local x=$1
    inner() {
      local v=$x
      (
        set -m
        (
          {
            v=$(
              x+=z
              printf '%s ' "99:$?:$x"
              echo "err:$x" >&2
            )
            echo "sub:$?:$v"
          } &>out
          echo "fd:$?"
          cat out
          exit 3
        ) &
        wait %1
        echo "wait:$?"
      )
    }
    inner "$x" next || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer ab "$x"
  if (( i == 2 )); then break; fi
done
echo "end:$?:$x"
