x=b
i=0
while (( i < 3 )); do
  (( ++i ))
  case "$x" in
    a*)
      trap 'echo "EXIT:$?:$x"' EXIT
      printf '%s ' "58:$x"
      (exit 2)
    ;&
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
  if [[ $x = b* ]]; then break; fi
  x+=a
done
