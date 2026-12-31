x=ab
i=0
until (( i >= 2 )); do
  (( ++i ))
  x+=a
  {
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        set -E
        trap 'echo "ERR:$?:$x"' ERR
        x+=z
        printf '%s\0' "66:$x"
        echo "err:$x" >&2
        trap - ERR
      }
      inner "$x" next || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer a b
  } 3>out 2>&1 >&3
  echo "fd:$?"
  cat out
  if (( i > 1 )); then break; fi
done
echo "end:$?:$x"
