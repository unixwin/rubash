x=by
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
i=0
while (( i < 2 )); do
  (( ++i ))
  for j in a b; do
    if [[ $x = b* ]]; then break 2; fi
    case "$x" in
      a*|b*)
        x+=z
        printf '%s ' "3:$x" >&2
        :
      ;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    :
  done
done
trap - DEBUG
exit "$?"
