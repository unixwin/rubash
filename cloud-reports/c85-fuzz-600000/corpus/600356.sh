x=by
outer() {
  local x=$1
  inner() {
    local v=$x
    {
      read -r v
      (( $# == 0 )) && {
        (( n+=1 ))
        printf '<%s>\n' "66:$?:$x"
        false
      } || echo "fallback:$?"
    } >>out 2>&1 <<<"in-$x"
    echo "fd:$?"
    cat out
  }
  inner b || echo "caught:$?"
  echo "fn:$?:$x"
}
outer "$x" b
