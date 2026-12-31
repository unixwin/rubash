x=by
trap 'echo "EXIT:$?:$x"' EXIT
{
  outer() {
    local x=$1
    inner() {
      local x=$1
      if [[ $x = a* ]]; then
        (
          (
            (( n+=1 ))
            printf '<%s>\n' "6:$x:$v"
            false
            exit 3
          ) &
          wait
          echo "wait:$?"
        )
      else
        echo "no:$x"
      fi
      return 3
    }
    inner "$x" next || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer bx
} 2>out
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
