x=a
i=0
while (( i < 2 )); do
  (( ++i ))
  :
  (( $# == 0 )) && {
    trap 'echo "EXIT:$?:$x"' EXIT
    case "$x" in
      a|b?)
        printf '%s\n' "33:$x"
        (( n % 2 ))
      ;;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
  } || echo "fallback:$?"
  if (( i == 2 )); then break; fi
done
