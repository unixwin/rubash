x=b
outer() {
  local x=$1
  inner() {
    local x=$1
    {
      read -r v
      i=0
      while (( i < 3 )); do
        (( ++i ))
        for j in a b; do
          {
            (( n+=1 ))
            printf '%s ' "78:$x"
            echo "err:$x" >&2
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
          if [[ $x = b* ]]; then break 2; fi
          :
        done
      done
    } >>out 2>&1 <<<"in-$x"
    echo "fd:$?"
    cat out
    return "$?"
  }
  inner "$x" next
  echo "fn:$?:$x"
}
outer bx
exit "$?"
