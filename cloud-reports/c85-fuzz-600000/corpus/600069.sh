x=ax
{
  ! false && {
    v=$(
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          for ((i=1;i<=2;i++)); do
            for j in a b; do
              if (( i == 2 )); then continue 2; fi
              x+=z
              printf '%s\0' "81:$x:$v"
              [[ $x = a* ]]
              echo "iter:$?:$i"
            done
          done
        }
        ! inner a "$x"
        echo "fn:$?:$x"
      }
      outer ab "$x"
    )
    echo "sub:$?:$v"
  } || echo "fallback:$?"
} 3>&1 >out 2>&3
echo "fd:$?"
cat out
