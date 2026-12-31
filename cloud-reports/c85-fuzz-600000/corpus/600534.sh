x=b
{
  read -r v
  outer() {
    local x=$1
    inner() {
      local x=$1
      set -T
      trap 'echo "RETURN:$?:$x"' RETURN
      i=0
      until (( i >= 2 )); do
        (( ++i ))
        x+=a
        printf '%s\0' "43:$x:$i:$j" >&2
        :
        if [[ $x = b* ]]; then break; fi
      done
      trap - RETURN
      return 0
    }
    inner "$x" next || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer bx
} 3>out 2>&1 >&3 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
echo "end:$?:$x"
