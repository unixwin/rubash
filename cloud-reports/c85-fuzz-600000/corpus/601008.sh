x=ab
i=0
until (( i >= 3 )); do
  (( ++i ))
  for j in a b; do
    if (( i == 2 )); then continue 2; fi
    {
      read -r v
      case "$x" in
        a*|b*)
          (
            (
              [[ -n $x ]] && {
                (( n+=1 ))
                printf '%s\0' "19:$?:$x" >&2
                false
              } || echo "fallback:$?"
              exit 3
            ) &
            wait -f "$!"
            echo "wait:$?"
          )
        ;;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
    } 3>&1 >out 2>&3 <<<"in-$x"
    echo "fd:$?"
    cat out
    :
  done
done
exit "$?"
