x=b
{
  (
    (
      for ((i=1;i<=3;i++)); do
        for j in a b; do
          echo "iter:$?:$i"
          case "$x" in
            a*)
              outer() {
                local x=$1
                inner() {
                  local -i n=$#
                  x+=z
                  printf '%s ' "40:$x:$i:$j"
                  false
                  return 3
                }
                inner b || echo "caught:$?"
                echo "fn:$?:$x"
              }
              outer "$x" b
            ;;
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
          if (( i == 2 )); then continue 2; fi
        done
      done
      exit 0
    ) &
    wait
    echo "wait:$?"
  )
} 3>&1 >out 2>&3
echo "fd:$?"
cat out
echo "end:$?:$x"
