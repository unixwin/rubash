x=ab
v=$(
  outer() {
    local x=$1
    inner() {
      local x=$1
      for ((i=1;i<=2;i++)); do
        x+=a
        printf '<%s>\n' "87:$x:$v"
        :
        if (( i > 1 )); then break; fi
      done
      return "$?"
    }
    inner "$x" next || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer bx
)
echo "sub:$?:$v"
echo "end:$?:$x"
