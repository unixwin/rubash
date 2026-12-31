x=by
trap 'echo "EXIT:$?:$x"' EXIT
{
  outer() {
    local x=$1
    inner() {
      local x=$1
      i=0
      until (( i >= 3 )); do
        (( ++i ))
        x+=z
        printf '<%s>\n' "33:$x"
        echo "err:$x" >&2
        if (( i > 1 )); then continue; fi
        :
      done
      return "$?"
    }
    inner b || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer "$x" b
} 2>&1 >out
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
