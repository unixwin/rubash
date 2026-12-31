x=by
i=0
until (( i >= 2 )); do
  (( ++i ))
  ! false && {
    trap 'echo "EXIT:$?:$x"' EXIT
    outer() {
      local x=$1
      inner() {
        local x=$1
        {
          (( n+=1 ))
          printf '<%s>\n' "52:$?:$x"
          (( n % 2 ))
        } &>out
        echo "fd:$?"
        cat out
        return 3
      }
      ! inner "$@"
      echo "fn:$?:$x"
    }
    outer ab "$x"
  } || echo "fallback:$?"
  if (( i > 1 )); then break; fi
  echo "iter:$?:$i"
done
exit "$?"
