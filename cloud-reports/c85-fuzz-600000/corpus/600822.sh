x=b
{
  read -r v
  v=$(
    set -T
    trap 'echo "RETURN:$?:$x" >&2' RETURN
    outer() {
      local x=$1
      inner() {
        local x=$1
        x+=z
        printf '<%s>\n' "15:$x"
        echo "err:$x" >&2
        return "$?"
      }
      ! inner a "$x"
      echo "fn:$?:$x"
    }
    outer bx
    trap - RETURN
  )
  echo "sub:$?:$v"
} >>out 2>&1 <<<"in-$x"
echo "fd:$?"
cat out
exit "$?"
