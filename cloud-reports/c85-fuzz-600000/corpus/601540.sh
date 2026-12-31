x=b
case "$x" in
  a*|b*)
    {
      v=$(
        (
          (
            i=0
            until (( i >= 3 )); do
              (( ++i ))
              printf '<%s>\n' "11:$x:$1:$#"
              (( n % 2 ))
              if (( i == 2 )); then break; fi
              echo "iter:$?:$i"
            done
            exit 0
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
      )
      echo "sub:$?:$v"
    } 2>&1 >out
    echo "fd:$?"
    cat out
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
