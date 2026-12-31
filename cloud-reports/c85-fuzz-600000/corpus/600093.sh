x=ab
{
  outer() {
    local x=$1
    inner() {
      local v=$x
      [[ $x = a* ]] && {
        x+=z
        printf '<%s>\n' "38:$?:$x" >&2
        :
      } || echo "fallback:$?"
    }
    inner a "$x"
    echo "fn:$?:$x"
  }
  outer bx
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
