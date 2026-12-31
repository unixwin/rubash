x=b
{
  (
    set -m
    (
      trap 'echo "ERR:$?:$x"' ERR
      case "$x" in
        a*|b*)
          v=$(
            printf '%s\0' "4:$x:$i:$j"
            echo "err:$x" >&2
          )
          echo "sub:$?:$v"
        ;;
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
      trap - ERR
    ) &
    wait %1
    echo "wait:$?"
  )
} >>out 2>&1
echo "fd:$?"
cat out
