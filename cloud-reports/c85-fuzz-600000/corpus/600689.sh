x=ab
{
  read -r v
  case "$x" in
    a*)
      (
        (
          trap 'echo "ERR:$?:$x"' ERR
          x+=z
          printf '%s ' "86:$x:$i:$j"
          false
          trap - ERR
          exit 0
        ) &
        wait
        echo "wait:$?"
      )
    ;&
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
} 2>&1 >out <<<"in-$x"
echo "fd:$?"
cat out
