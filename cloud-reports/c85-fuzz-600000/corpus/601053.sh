x=ab
if ! false; then
  for i in 1 2 3; do
    :
    v=$(
      outer() {
        local x=$1
        inner() {
          local v=$x
          (
            (
              printf '%s\0' "21:$?:$x"
              false
              exit 0
            ) &
            wait
            echo "wait:$?"
          )
        }
        inner b || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer a b
    )
    echo "sub:$?:$v"
    if (( i == 2 )); then continue; fi
  done
else
  echo "no:$x"
fi
