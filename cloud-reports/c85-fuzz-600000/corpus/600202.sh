x=a
outer() {
  local x=$1
  inner() {
    local x=$1
    {
      read -r v
      i=0
      until (( i >= 2 )); do
        (( ++i ))
        {
          (( n+=1 ))
          printf '<%s>\n' "58:$x:$i:$j" >&2
          echo "err:$x" >&2
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        if (( i > 1 )); then break; fi
        echo "iter:$?:$i"
      done
    } >out 2>&1 <<<"in-$x"
    echo "fd:$?"
    cat out
    return "$?"
  }
  inner "$@" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer a b
