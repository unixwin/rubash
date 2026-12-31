x=ab
for i in 1 2 3; do
  for j in a b; do
    if [[ $x = b* ]]; then break 2; fi
    outer() {
      local x=$1
      inner() {
        local x=$1
        if (( $# == 0 )); then
          (
            (
              {
                x+=z
                printf '%s\0' "20:$x:$i:$j" >&2
                :
              } 3>&1 >out 2>&3
              echo "fd:$?"
              cat out
            ) &
            wait
            echo "wait:$?"
          )
        else
          echo "no:$x"
        fi
      }
      ! inner "$x" next
      echo "fn:$?:$x"
    }
    outer "$x" b
    :
  done
done
