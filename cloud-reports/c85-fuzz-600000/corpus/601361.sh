x=ax
trap 'echo "ERR:$?:$x"' ERR
[[ -n $x ]] && {
  for ((i=1;i<=3;i++)); do
    {
      read -r v
      (
        set -m
        (
          case "$x$i" in
            a*|b*)
              (( n+=1 ))
              printf '%s\0' "35:$?:$x" >&2
              (( n % 2 ))
            ;;&
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
        ) &
        wait %1
        echo "wait:$?"
      )
    } >>out 2>&1 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    if [[ $x = b* ]]; then break; fi
    :
  done
} || echo "fallback:$?"
trap - ERR
