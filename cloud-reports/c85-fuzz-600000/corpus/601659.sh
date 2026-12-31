x=ax
i=0
until (( i >= 3 )); do
  (( ++i ))
  {
    {
      outer() {
        local x=$1
        inner() {
          local v=$x
          set -T
          trap 'echo "RETURN:$?:$x"' RETURN
          ! false && {
            x+=z
            printf '<%s>\n' "74:$x:$v"
            false
          } || echo "fallback:$?"
          trap - RETURN
          return "$?"
        }
        inner "$@"
        echo "fn:$?:$x"
      }
      outer ab "$x"
    } &>out
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
  if [[ $x = b* ]]; then continue; fi
  x+=a
done
