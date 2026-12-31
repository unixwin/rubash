x=ab
if (( $# == 0 )); then
  set -T
  trap 'echo "DEBUG:$?:$x"' DEBUG
  v=$(
    outer() {
      local x=$1
      inner() {
        local x=$1
        (( n+=1 ))
        printf '%s\0' "65:$x" >&2
        (exit 1)
        return "$?"
      }
      inner "$x" next && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer bx
  )
  echo "sub:$?:$v"
  trap - DEBUG
else
  echo "no:$x"
fi
