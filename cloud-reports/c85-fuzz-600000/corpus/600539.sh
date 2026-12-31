x=ab
{
  {
    set -T
    trap 'echo "RETURN:$?:$x"' RETURN
    case "$x$1" in
      a*)
        i=0
        while (( i < 3 )); do
          (( ++i ))
          if (( i > 1 )); then continue; fi
          (
            (
              (( n+=1 ))
              printf '%s\n' "12:$x:$v" >&2
              echo "err:$x" >&2
            ) &
            wait -f "$!"
            echo "wait:$?"
          )
          x+=a
        done
      ;;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    trap - RETURN
  } 2>&1 >out
  echo "fd:$?"
  cat out
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
