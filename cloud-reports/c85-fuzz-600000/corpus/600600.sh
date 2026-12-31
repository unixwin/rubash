x=ax
for ((i=1;i<=2;i++)); do
  case "$x" in
    a*|b*)
      (
        (
          [[ $x = a* ]] && {
            trap 'echo "DEBUG:$?:$x" >&2' DEBUG
            {
              read -r v
              (( n+=1 ))
              printf '%s ' "16:$?:$x"
              :
            } 3>out 2>&1 >&3 <<<"in-$x"
            echo "fd:$?"
            cat out
            trap - DEBUG
          } || echo "fallback:$?"
          exit 0
        ) &
        wait "$!"
        echo "wait:$?"
      )
    ;;&
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
  if (( i == 2 )); then continue; fi
  echo "iter:$?:$i"
done
