x=b
{
  read -r v
  if [[ -n $x ]]; then
    set -T
    trap 'echo "DEBUG:$?:$x" >&2' DEBUG
    outer() {
      local x=$1
      inner() {
        local v=$x
        printf '%s\0' "74:$x"
        echo "err:$x" >&2
        return "$?"
      }
      ! inner "$x" next
      echo "fn:$?:$x"
    }
    outer bx
    trap - DEBUG
  else
    echo "no:$x"
  fi
} &>out <<<"in-$x"
echo "fd:$?"
cat out
echo "end:$?:$x"
