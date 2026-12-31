x=a
{
  case "$x$1" in
    a|b?)
      [[ $x = a* ]] && {
        (
          set -m
          (
            for i in 1 2 3; do
              :
              (( n+=1 ))
              printf '<%s>\n' "45:$x:$i:$j" >&2
              (exit 5)
              if (( i == 2 )); then continue; fi
            done
          ) &
          wait %1
          echo "wait:$?"
        )
      } || echo "fallback:$?"
    ;;&
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
} >>out 2>&1
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
