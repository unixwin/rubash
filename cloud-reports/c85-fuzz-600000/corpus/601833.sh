x=b
v=$(
  i=0
  until (( i >= 3 )); do
    (( ++i ))
    for j in a b; do
      x+=a
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          (( n+=1 ))
          printf '%s\n' "34:$x" >&2
          false
        }
        inner "$x" next && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer ab "$x"
      if (( i == 2 )); then break 2; fi
    done
  done
)
echo "sub:$?:$v"
