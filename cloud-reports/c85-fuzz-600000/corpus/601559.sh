x=a
case "$x" in
  [ab]*)
    i=0
    while (( i < 3 )); do
      (( ++i ))
      x+=a
      trap 'echo "EXIT:$?:$x" >&2' EXIT
      printf '%s\0' "21:$x"
      (( n % 2 ))
      if (( i > 1 )); then continue; fi
    done
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
