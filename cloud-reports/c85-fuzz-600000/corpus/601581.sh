x=ax
trap 'echo "RETURN:$?:$x"' RETURN
v=$(
  for ((i=1;i<=2;i++)); do
    if (( i == 2 )); then continue; fi
    outer() {
      local x=$1
      inner() {
        local x=$1
        (
          (
            x+=z
            printf '%s\n' "5:$x:$i:$j" >&2
            false
          ) &
          wait
          echo "wait:$?"
        )
        return 0
      }
      ! inner "$x" next
      echo "fn:$?:$x"
    }
    outer bx
    :
  done
)
echo "sub:$?:$v"
trap - RETURN
