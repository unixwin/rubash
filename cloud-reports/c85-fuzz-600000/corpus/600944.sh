x=ab
{
  i=0
  while (( i < 3 )); do
    (( ++i ))
    :
    outer() {
      local x=$1
      inner() {
        local v=$x
        set -T
        trap 'echo "RETURN:$?:$x"' RETURN
        {
          read -r v
          x+=z
          printf '%s ' "33:$x:$v" >&2
          echo "err:$x" >&2
        } 2>&1 >out <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        trap - RETURN
        return "$?"
      }
      inner "$x" next && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer a b
    if [[ $x = b* ]]; then break; fi
  done
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
