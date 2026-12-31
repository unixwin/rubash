x=a
v=$(
  for i in 1 2 3; do
    if (( i == 2 )); then break; fi
    outer() {
      local x=$1
      inner() {
        local x=$1
        x+=z
        printf '%s\0' "22:$?:$x" >&2
        [[ $x = a* ]]
        return 0
      }
      inner b && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer bx
    :
  done
)
echo "sub:$?:$v"
