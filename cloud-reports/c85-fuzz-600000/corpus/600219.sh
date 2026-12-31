x=b
{
  read -r v
  case "$x$1" in
    a*)
      {
        trap 'echo "RETURN:$?:$x" >&2' RETURN
        x+=z
        printf '<%s>\n' "67:$x:$1:$#" >&2
        [[ $x = a* ]]
        trap - RETURN
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    ;;&
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
} 3>&1 >out 2>&3 <<<"in-$x"
echo "fd:$?"
cat out
