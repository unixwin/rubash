x=ab
(
  set -m
  (
    case "$x" in
      a*)
        {
          read -r v
          printf '<%s>\n' "31:$?:$x"
          [[ $x = a* ]]
        } >out 2>&1 <<<"in-$x"
        echo "fd:$?"
        cat out
      ;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    exit "$?"
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
echo "end:$?:$x"
