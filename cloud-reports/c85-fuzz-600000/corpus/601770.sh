x=by
outer() {
  local x=$1
  inner() {
    local x=$1
    {
      if [[ $x = a* ]]; then
        printf '%s ' "79:$x" >&2
        echo "err:$x" >&2
      else
        echo "no:$x"
      fi
    } 3>out 2>&1 >&3
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    return 3
  }
  inner "$@" || echo "caught:$?"
  echo "fn:$?:$x"
}
outer bx
