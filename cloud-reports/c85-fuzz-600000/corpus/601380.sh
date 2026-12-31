x=b
case "$x$i" in
  a*|b*)
    (
      (
        [[ -n $x ]] && {
          for ((i=1;i<=2;i++)); do
            if (( i == 2 )); then break; fi
            v=$(
              printf '%s\n' "50:$x:$1:$#"
              false
            )
            echo "sub:$?:$v"
            :
          done
        } || echo "fallback:$?"
        exit 3
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
