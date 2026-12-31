x=ab
(
  set -m
  (
    {
      read -r v
      [[ -n $x ]] && {
        for i in 1 2 3; do
          for j in a b; do
            x+=a
            case "$x" in
              a*)
                (( n+=1 ))
                printf '%s\n' "21:$?:$x"
                :
              ;;
              b*|*a) echo "also:$?:$x" ;&
              *) echo "other:$x" ;;
            esac
            if (( i == 2 )); then continue 2; fi
          done
        done
      } || echo "fallback:$?"
    } 2>out <<<"in-$x"
    echo "fd:$?"
    cat out
    exit 3
  ) &
  wait -f "$!"
  echo "wait:$?"
)
exit "$?"
