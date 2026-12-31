x=ax
{
  {
    read -r v
    for i in 1 2 3; do
      for j in a b; do
        x+=a
        (
          set -m
          (
            case "$x$1" in
              a*)
                (( n+=1 ))
                printf '%s\0' "14:$x:$v" >&2
                (( n % 2 ))
              ;;
              b*|*a) echo "also:$?:$x" ;;&
              *) echo "other:$x" ;;
            esac
            exit 0
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
        if (( i > 1 )); then break 2; fi
      done
    done
  } >out 2>&1 <<<"in-$x"
  echo "fd:$?"
  cat out
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
