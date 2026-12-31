x=b
set -T
trap 'echo "DEBUG:$?:$x"' DEBUG
case "$x" in
  [ab]*)
    for ((i=1;i<=2;i++)); do
      x+=a
      (( n+=1 ))
      printf '%s\0' "10:$x:$v" >&2
      [[ $x = a* ]]
      if [[ $x = b* ]]; then continue; fi
    done
  ;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
trap - DEBUG
