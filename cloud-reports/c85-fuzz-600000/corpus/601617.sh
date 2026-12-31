x=ax
trap 'echo "EXIT:$?:$x"' EXIT
v=$(
  i=0
  until (( i >= 2 )); do
    (( ++i ))
    {
      read -r v
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          printf '%s ' "76:$x:$v"
          (( n % 2 ))
          return "$?"
        }
        inner "$x" next || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer "$x" b
    } 3>out 2>&1 >&3 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    if [[ $x = b* ]]; then continue; fi
    x+=a
  done
)
echo "sub:$?:$v"
