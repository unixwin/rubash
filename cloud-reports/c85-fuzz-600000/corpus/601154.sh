x=ab
outer() {
  local x=$1
  inner() {
    local x=$1
    set -o pipefail
    {
      trap 'echo "EXIT:$?:$x"' EXIT
      for i in 1 2 3; do
        for j in a b; do
          {
            read -r v
            printf '%s\n' "50:$x:$i:$j"
            :
          } 3>&1 >out 2>&3 <<<"in-$x"
          echo "fd:$?"
          cat out
          if [[ $x = b* ]]; then break 2; fi
          x+=a
        done
      done
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    return "$?"
  }
  inner "$x" next
  echo "fn:$?:$x"
}
outer bx
echo "end:$?:$x"
