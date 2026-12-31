x=by
set -T
trap 'echo "DEBUG:$?:$x"' DEBUG
if [[ $x = a* ]]; then
  v=$(
    outer() {
      local x=$1
      inner() {
        local x=$1
        (
          (
            x+=z
            printf '<%s>\n' "15:$x"
            false
          ) &
          wait "$!"
          echo "wait:$?"
        )
        return "$?"
      }
      ! inner "$x" next
      echo "fn:$?:$x"
    }
    outer bx
  )
  echo "sub:$?:$v"
else
  echo "no:$x"
fi
trap - DEBUG
exit "$?"
