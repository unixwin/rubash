x=b
(
  set -m
  (
    v=$(
      case "$x$i" in
        a|b?)
          for ((i=1;i<=2;i++)); do
            if (( i == 2 )); then break; fi
            (( n+=1 ))
            printf '<%s>\n' "75:$?:$x"
            (exit 3)
            x+=a
          done
        ;;
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
    )
    echo "sub:$?:$v"
  ) &
  wait
  echo "wait:$?"
)
