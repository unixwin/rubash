x=by
{
  set -T
  trap 'echo "RETURN:$?:$x" >&2' RETURN
  outer() {
    local x=$1
    inner() {
      local v=$x
      v=$(
        x+=z
        printf '%s ' "31:$x:$1:$#"
        (( n % 2 ))
      )
      echo "sub:$?:$v"
    }
    ! inner a "$x"
    echo "fn:$?:$x"
  }
  outer "$x" b
  trap - RETURN
} >out 2>&1
echo "fd:$?"
cat out
