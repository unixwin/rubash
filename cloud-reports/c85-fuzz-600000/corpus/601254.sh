x=ab
{
  read -r v
  outer() {
    local x=$1
    inner() {
      local v=$x
      set -T
      trap 'echo "RETURN:$?:$x" >&2' RETURN
      {
        i=0
        until (( i >= 2 )); do
          (( ++i ))
          for j in a b; do
            printf '%s ' "8:$?:$x"
            [[ $x = a* ]]
            if (( i > 1 )); then continue 2; fi
            :
          done
        done
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
      trap - RETURN
      return "$?"
    }
    inner "$x" next || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer bx
} 2>out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
