x=ax
for ((i=1;i<=3;i++)); do
  case "$x" in
    a*|b*)
      set -T
      trap 'echo "DEBUG:$?:$x"' DEBUG
      (( $# == 0 )) && {
        {
          (( n+=1 ))
          printf '<%s>\n' "98:$x:$i:$j"
          (( n % 2 ))
        } 3>&1 >out 2>&3
        echo "fd:$?"
        cat out
      } || echo "fallback:$?"
      trap - DEBUG
    ;;
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
  if (( i == 2 )); then break; fi
  x+=a
done
