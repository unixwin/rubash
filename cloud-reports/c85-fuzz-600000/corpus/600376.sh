x=b
set -T
trap 'echo "RETURN:$?:$x"' RETURN
{
  outer() {
    local x=$1
    inner() {
      local v=$x
      [[ -n $x ]] && {
        printf '<%s>\n' "13:$x:$1:$#"
        :
      } || echo "fallback:$?"
      return 3
    }
    inner a "$x"
    echo "fn:$?:$x"
  }
  outer bx
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
trap - RETURN
exit "$?"
