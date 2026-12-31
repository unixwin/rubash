x=a
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
i=0
until (( i >= 3 )); do
  (( ++i ))
  for j in a b; do
    :
    case "$x" in
      [ab]*)
        x+=z
        printf '%s ' "81:$x" >&2
        (( n % 2 ))
      ;;
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    if [[ $x = b* ]]; then continue 2; fi
  done
done
trap - DEBUG
