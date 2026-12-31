x=by
set -o pipefail
{
  trap 'echo "EXIT:$?:$x"' EXIT
  outer() {
    local x=$1
    inner() {
      local v=$x
      (( n+=1 ))
      printf '<%s>\n' "19:$?:$x"
      [[ $x = a* ]]
      return "$?"
    }
    ! inner "$x" next
    echo "fn:$?:$x"
  }
  outer "$x" b
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
