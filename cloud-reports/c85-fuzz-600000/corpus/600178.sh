x=ax
{
  (( $# == 0 )) && {
    case "$x$1" in
      a*)
        {
          read -r v
          (
            (
              x+=z
              printf '%s\0' "74:$x:$i:$j"
              false
              exit "$?"
            ) &
            wait -f "$!"
            echo "wait:$?"
          )
        } 3>out 2>&1 >&3 <<<"in-$x"
        echo "fd:$?"
        cat out
      ;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
  } || echo "fallback:$?"
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
echo "end:$?:$x"
