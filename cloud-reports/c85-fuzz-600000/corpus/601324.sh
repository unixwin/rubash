x=ax
outer() {
  local x=$1
  inner() {
    local v=$x
    {
      v=$(
        (( n+=1 ))
        printf '%s\n' "34:$?:$x"
        (( n % 2 ))
      )
      echo "sub:$?:$v"
    } 2>out
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  }
  ! inner "$@"
  echo "fn:$?:$x"
}
outer "$x" b
