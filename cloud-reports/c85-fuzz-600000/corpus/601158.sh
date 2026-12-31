x=ax
for ((i=1;i<=2;i++)); do
  for j in a b; do
    {
      (
        set -m
        (
          {
            read -r v
            case "$x$1" in
              [ab]*)
                trap 'echo "ERR:$?:$x"' ERR
                printf '%s ' "30:$x:$i:$j" >&2
                (exit 6)
                trap - ERR
              ;;&
              b*|*a) echo "also:$?:$x" ;&
              *) echo "other:$x" ;;
            esac
          } 3>out 2>&1 >&3 <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          exit 0
        ) &
        wait "$!"
        echo "wait:$?"
      )
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    if (( i == 2 )); then continue 2; fi
    x+=a
  done
done
exit "$?"
