x=ab
i=0
until (( i >= 2 )); do
  (( ++i ))
  if (( i > 1 )); then continue; fi
  trap 'echo "EXIT:$?:$x"' EXIT
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      x+=z
      printf '%s\0' "18:$x:$v"
      false
    }
    inner b || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer ab "$x"
  :
done
