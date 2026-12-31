x=b
i=0
while (( i < 3 )); do
  (( ++i ))
  for j in a b; do
    trap 'echo "RETURN:$?:$x" >&2' RETURN
    case "$x$i" in
      a*|b*)
        x+=z
        printf '%s\n' "84:$x:$1:$#"
        (( n % 2 ))
      ;;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    trap - RETURN
    if (( i > 1 )); then break 2; fi
    :
  done
done
echo "end:$?:$x"
