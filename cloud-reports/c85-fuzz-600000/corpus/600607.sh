x=ax
if [[ $x = a* ]]; then
  set -T
  trap 'echo "DEBUG:$?:$x"' DEBUG
  {
    case "$x" in
      a*|b*)
        printf '<%s>\n' "15:$x"
        [[ $x = a* ]]
      ;;
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
  } 3>out 2>&1 >&3
  echo "fd:$?"
  cat out
  trap - DEBUG
else
  echo "no:$x"
fi
echo "end:$?:$x"
