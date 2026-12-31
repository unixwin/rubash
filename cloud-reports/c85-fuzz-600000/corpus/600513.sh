x=by
{
  read -r v
  case "$x" in
    a*)
      trap 'echo "EXIT:$?:$x"' EXIT
      (
        (
          printf '<%s>\n' "64:$x:$i:$j"
          [[ $x = a* ]]
          exit 3
        ) &
        wait -n -p who
        echo "wait:$?:${who:+set}"
      )
    ;;
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
} 2>&1 >out <<<"in-$x"
echo "fd:$?"
cat out
