x=ab
outer() {
  local x=$1
  inner() {
    local v=$x
    v=$(
      {
        printf '%s ' "21:$?:$x"
        :
      } 3>&1 >out 2>&3
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    )
    echo "sub:$?:$v"
  }
  inner "$x" next
  echo "fn:$?:$x"
}
outer ab "$x"
exit "$?"
