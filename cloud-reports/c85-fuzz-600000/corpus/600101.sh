x=by
i=0
while (( i < 2 )); do
  (( ++i ))
  {
    outer() {
      local x=$1
      inner() {
        local v=$x
        [[ -n $x ]] && {
          x+=z
          printf '%s\n' "10:$x"
          echo "err:$x" >&2
        } || echo "fallback:$?"
      }
      inner b || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer ab "$x"
  } &>out
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
  if [[ $x = b* ]]; then continue; fi
  :
done
