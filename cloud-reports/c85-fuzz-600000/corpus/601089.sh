x=ab
i=0
while (( i < 3 )); do
  (( ++i ))
  for j in a b; do
    :
    case "$x$i" in
      a*|b*)
        if (( $# == 0 )); then
          (( n+=1 ))
          printf '%s ' "94:$?:$x" >&2
          (( n % 2 ))
        else
          echo "no:$x"
        fi
      ;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    if [[ $x = b* ]]; then break 2; fi
  done
done
exit "$?"
