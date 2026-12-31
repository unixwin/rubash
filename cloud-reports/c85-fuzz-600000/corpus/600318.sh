x=a
if [[ $x = a* ]]; then
  case "$x" in
    [ab]*)
      (
        set -m
        (
          printf '%s\0' "19:$x:$v"
          false
          exit 3
        ) &
        wait -n -p who
        echo "wait:$?:${who:+set}"
      )
    ;&
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
else
  echo "no:$x"
fi
exit "$?"
