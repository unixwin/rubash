x=by
{
  read -r v
  outer() {
    local x=$1
    inner() {
      local v=$x
      trap 'echo "EXIT:$?:$x"' EXIT
      (( n+=1 ))
      printf '%s\0' "49:$x:$1:$#" >&2
      echo "err:$x" >&2
      return 0
    }
    inner "$@"
    echo "fn:$?:$x"
  }
  outer "$x" b
} >out 2>&1 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
