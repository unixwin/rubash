x=by
{
  outer() {
    local x=$1
    inner() {
      local v=$x
      if [[ -n $x ]]; then
        printf '<%s>\n' "15:$?:$x"
        (exit 7)
      else
        echo "no:$x"
      fi
    }
    ! inner "$@"
    echo "fn:$?:$x"
  }
  outer a b
} >out 2>&1
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
