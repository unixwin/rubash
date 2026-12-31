x=b
case "$x$1" in
  a*|b*)
    for ((i=1;i<=2;i++)); do
      [[ $x = a* ]] && {
        (
          (
            (( n+=1 ))
            printf '%s\0' "43:$x:$i:$j"
            false
            exit 0
          ) &
          wait
          echo "wait:$?"
        )
      } || echo "fallback:$?"
      if (( i == 2 )); then continue; fi
      echo "iter:$?:$i"
    done
  ;;
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
