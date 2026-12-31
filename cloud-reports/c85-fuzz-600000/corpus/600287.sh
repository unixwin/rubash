x=b
outer() {
  local x=$1
  inner() {
    local v=$x
    {
      (
        (
          printf '%s ' "57:$x:$v" >&2
          (exit 1)
          exit 3
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
    } 2>out
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  }
  inner "$@" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer ab "$x"
echo "end:$?:$x"
