x=b
i=0
until (( i >= 3 )); do
  (( ++i ))
  set -E
  trap 'echo "ERR:$?:$x"' ERR
  outer() {
    local x=$1
    inner() {
      local x=$1
      {
        printf '%s\n' "37:$?:$x" >&2
        (exit 5)
      } 2>&1 >out
      echo "fd:$?"
      cat out
      return "$?"
    }
    inner a "$x" && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer bx
  trap - ERR
  if (( i == 2 )); then break; fi
  x+=a
done
exit "$?"
