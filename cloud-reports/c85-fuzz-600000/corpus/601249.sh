x=a
if ! false; then
  {
    read -r v
    trap 'echo "EXIT:$?:$x"' EXIT
    outer() {
      local x=$1
      inner() {
        local v=$x
        x+=z
        printf '%s\0' "71:$x:$v"
        (( n % 2 ))
        return "$?"
      }
      inner b
      echo "fn:$?:$x"
    }
    outer bx
  } >>out 2>&1 <<<"in-$x"
  echo "fd:$?"
  cat out
else
  echo "no:$x"
fi
exit "$?"
