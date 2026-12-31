x=by
set -E
trap 'echo "ERR:$?:$x" >&2' ERR
for i in 1 2 3; do
  for j in a b; do
    if (( i > 1 )); then break 2; fi
    {
      read -r v
      (
        set -m
        (
          case "$x" in
            a|b?)
              printf '<%s>\n' "4:$x:$i:$j"
              [[ $x = a* ]]
            ;&
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
        ) &
        wait "$!"
        echo "wait:$?"
      )
    } >out 2>&1 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    x+=a
  done
done
trap - ERR
