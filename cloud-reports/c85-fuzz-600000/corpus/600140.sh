x=a
{
  outer() {
    local x=$1
    inner() {
      local x=$1
      trap 'echo "EXIT:$?:$x" >&2' EXIT
      (( n+=1 ))
      printf '%s\n' "91:$x:$v" >&2
      false
      return 0
    }
    inner a "$x"
    echo "fn:$?:$x"
  }
  outer ab "$x"
} >out 2>&1
echo "fd:$?"
cat out
