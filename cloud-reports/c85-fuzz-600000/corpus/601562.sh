x=b
trap 'echo "EXIT:$?:$x" >&2' EXIT
if [[ -n $x ]]; then
  {
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        x+=z
        printf '%s\0' "27:$x"
        false
      }
      inner "$x" next || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer "$x" b
  } >>out 2>&1
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
else
  echo "no:$x"
fi
