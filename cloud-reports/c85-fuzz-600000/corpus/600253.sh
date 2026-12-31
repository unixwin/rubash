x=b
(
  set -m
  (
    {
      case "$x" in
        a|b?)
          for i in 1 2 3; do
            (( n+=1 ))
            printf '<%s>\n' "49:$?:$x"
            [[ $x = a* ]]
            if (( i > 1 )); then continue; fi
            :
          done
        ;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
    } 3>out 2>&1 >&3
    echo "fd:$?"
    cat out
    exit 3
  ) &
  wait -f %+
  echo "wait:$?"
)
