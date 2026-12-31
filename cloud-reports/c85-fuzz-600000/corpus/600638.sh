x=by
outer() {
  local x=$1
  inner() {
    local v=$x
    {
      if (( $# == 0 )); then
        x+=z
        printf '%s\n' "91:$?:$x"
        false
      else
        echo "no:$x"
      fi
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    return 0
  }
  inner "$x" next || echo "caught:$?"
  echo "fn:$?:$x"
}
outer ab "$x"
