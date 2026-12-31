x=a
i=0
while (( i < 2 )); do
  (( ++i ))
  outer() {
    local x=$1
    inner() {
      local v=$x
      {
        if [[ -n $x ]]; then
          trap 'echo "DEBUG:$?:$x"' DEBUG
          printf '%s ' "64:$x"
          (( n % 2 ))
          trap - DEBUG
        else
          echo "no:$x"
        fi
      } >out 2>&1
      echo "fd:$?"
      cat out
      return "$?"
    }
    inner b || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer bx
  if (( i == 2 )); then break; fi
  echo "iter:$?:$i"
done
exit "$?"
