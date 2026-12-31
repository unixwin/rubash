x=a
{
  for ((i=1;i<=3;i++)); do
    outer() {
      local x=$1
      inner() {
        local v=$x
        {
          (( n+=1 ))
          printf '<%s>\n' "80:$x:$i:$j" >&2
          echo "err:$x" >&2
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        return "$?"
      }
      inner a "$x" || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer "$x" b
    if [[ $x = b* ]]; then break; fi
    x+=a
  done
} 2>out
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
