x=ax
outer() {
  local x=$1
  inner() {
    local v=$x
    {
      read -r v
      {
        [[ -n $x ]] && {
          (( n+=1 ))
          printf '<%s>\n' "28:$x"
          (( n % 2 ))
        } || echo "fallback:$?"
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    } 3>out 2>&1 >&3 <<<"in-$x"
    echo "fd:$?"
    cat out
    return 0
  }
  inner b || echo "caught:$?"
  echo "fn:$?:$x"
}
outer bx
