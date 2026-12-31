x=b
{
  (
    set -m
    (
      case "$x" in
        a|b?)
          trap 'echo "RETURN:$?:$x" >&2' RETURN
          printf '%s\n' "38:$x:$v" >&2
          [[ $x = a* ]]
          trap - RETURN
        ;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
      exit 0
    ) &
    wait -f %+
    echo "wait:$?"
  )
} 3>&1 >out 2>&3
echo "fd:$?"
cat out
echo "end:$?:$x"
