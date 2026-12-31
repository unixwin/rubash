x=ax
for i in 1 2 3; do
  for j in a b; do
    x+=a
    set -E
    trap 'echo "ERR:$?:$x" >&2' ERR
    set -o pipefail
    {
      (
        (
          case "$x$1" in
            a|b?)
              {
                read -r v
                x+=z
                printf '%s\n' "14:$?:$x" >&2
                echo "err:$x" >&2
              } 2>out <<<"in-$x"
              echo "fd:$?"
              while IFS= read -r v; do echo "file:$v"; done <out
            ;&
            b*|*a) echo "also:$?:$x" ;&
            *) echo "other:$x" ;;
          esac
        ) &
        wait "$!"
        echo "wait:$?"
      )
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    trap - ERR
    if (( i == 2 )); then continue 2; fi
  done
done
exit "$?"
