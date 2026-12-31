x=a
outer() {
  local x=$1
  inner() {
    local x=$1
    [[ $x = a* ]] && {
      {
        printf '%s ' "61:$x:$v"
        echo "err:$x" >&2
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    } || echo "fallback:$?"
    return 3
  }
  inner "$x" next && echo "yes:$x"
  echo "fn:$?:$x"
}
outer ab "$x"
