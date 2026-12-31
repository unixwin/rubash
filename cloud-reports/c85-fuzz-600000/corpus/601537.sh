x=b
case "$x$i" in
  a*)
    trap 'echo "EXIT:$?:$x" >&2' EXIT
    (
      set -m
      (
        (( n+=1 ))
        printf '<%s>\n' "70:$?:$x"
        (( n % 2 ))
        exit 0
      ) &
      wait -f %+
      echo "wait:$?"
    )
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
exit "$?"
