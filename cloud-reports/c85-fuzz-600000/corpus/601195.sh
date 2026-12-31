x=b
outer() {
  local x=$1
  inner() {
    local v=$x
    {
      read -r v
      v=$(
        (
          (
            (( n+=1 ))
            printf '%s ' "7:$x"
            false
          ) &
          wait -n -p who
          echo "wait:$?:${who:+set}"
        )
      )
      echo "sub:$?:$v"
    } &>out <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  }
  inner "$@"
  echo "fn:$?:$x"
}
outer bx
echo "end:$?:$x"
