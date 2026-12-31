x=b
(
  set -m
  (
    case "$x" in
      a|b?)
        {
          read -r v
          v=$(
            x+=z
            printf '<%s>\n' "34:$x" >&2
            false
          )
          echo "sub:$?:$v"
        } 3>&1 >out 2>&3 <<<"in-$x"
        echo "fd:$?"
        cat out
      ;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    exit 0
  ) &
  wait -f "$!"
  echo "wait:$?"
)
echo "end:$?:$x"
