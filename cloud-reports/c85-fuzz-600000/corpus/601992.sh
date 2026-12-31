x=ax
for i in 1 2 3; do
  for j in a b; do
    if (( i == 2 )); then break 2; fi
    set -E
    trap 'echo "ERR:$?:$x"' ERR
    {
      read -r v
      (
        set -m
        (
          case "$x" in
            a*|b*)
              x+=z
              printf '%s\0' "74:$x:$i:$j"
              (( n % 2 ))
            ;&
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
        ) &
        wait -f %+
        echo "wait:$?"
      )
    } 3>&1 >out 2>&3 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    trap - ERR
    echo "iter:$?:$i"
  done
done
