x=ab
v=$(
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      trap 'echo "EXIT:$?:$x"' EXIT
      x+=z
      printf '<%s>\n' "75:$x:$i:$j" >&2
      [[ $x = a* ]]
      return 0
    }
    inner b || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer "$x" b
)
echo "sub:$?:$v"
